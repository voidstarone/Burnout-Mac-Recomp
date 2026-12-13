/*
 * macOS host for the Burnout Paradise: The Ultimate Box port (lazy JIT image).
 *
 * Runs port_entry_ex(game_root, user_root, nls) on its own pthread with the
 * 16 MiB host stack required by the runtime, shows the game window
 * (mac_game_window.m: Metal surface handed to the image through
 * port_set_native_window, windowed or native full screen), lists the screen's
 * resolutions for the game's options, translates keyboard events into Win32 VK
 * codes for port_post_host_input, and owns the menu bar and run loop.
 *
 * No game code, no assets and no license data live in this file.
 */
#import <Cocoa/Cocoa.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <sys/stat.h>
#include <limits.h>
#include <unistd.h>
#include <dlfcn.h>

#include "port_host_api.h"
#include "port_online.h"
#include "mac_tunnel.h"
#include "mac_gamepad.h"
#include "mac_game_mode.h"
#include "mac_recomplauncher.h"
#import "mac_game_window.h"
#import "mac_launcher_settings.h"
#import "mac_launcher_window.h"
#import "mac_launch.h"
#import "mac_game_install.h"

/* --- image entry points (linked into the same binary) ------------------- */
extern int port_entry_ex(const char *game_root, const char *user_root,
                         const char *nls_path);
extern int port_set_native_window(void *window, int width, int height);
extern int port_post_host_input(uint32_t type, uint32_t x, uint32_t y,
                                uint32_t code);
extern void port_set_display_modes(int desktop_width, int desktop_height,
                                   const uint32_t *sizes, int count);
extern void port_set_backbuffer_listener(void (*listener)(void *context, int width, int height),
                                         void *context);

/* The game's options list at most 40 resolutions. */
#define MAX_DISPLAY_MODES 40

/* --- game thread -------------------------------------------------------- */
typedef struct {
    const char *game_root;
    const char *user_root;
    const char *nls;
} HostArgs;

static void *game_thread(void *arg) {
    HostArgs *a = (HostArgs *)arg;
    int rc = port_entry_ex(a->game_root, a->user_root, a->nls);
    fprintf(stderr, "PORT_RESULT rc=%d\n", rc);
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSApp terminate:nil];
    });
    return NULL;
}

/* --- --auto-enter: confirm the start screens, for unattended tests ------- */
/* Title screen, main menu and the new-game licence screens each wait for
 * Enter. Presses it at a steady pace until the player touches a key, or for
 * AUTOPILOT_SECONDS at most. Main thread only. */
#define AUTOPILOT_PERIOD 1.5
#define AUTOPILOT_SECONDS 75.0
#define VK_RETURN 0x0D
static NSTimer *g_autopilot;
static void autopilot_stop(void) {
    if (!g_autopilot) return;
    [g_autopilot invalidate];
    g_autopilot = nil;
    fprintf(stderr, "PORT_NOTE --auto-enter: automatic Enter presses stopped\n");
}
static void autopilot_start(void) {
    NSDate *end = [[NSDate dateWithTimeIntervalSinceNow:AUTOPILOT_SECONDS] retain];
    g_autopilot = [NSTimer scheduledTimerWithTimeInterval:AUTOPILOT_PERIOD repeats:YES block:^(NSTimer *timer) {
        if ([end timeIntervalSinceNow] < 0) { autopilot_stop(); return; }
        port_post_host_input(PORT_GU_INPUT_KEY_DOWN, 0, 0, VK_RETURN);
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.1 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
            port_post_host_input(PORT_GU_INPUT_KEY_UP, 0, 0, VK_RETURN);
        });
    }];
}

/* --- keyboard: macOS keyCode -> Win32 VK -------------------------------- */
/* The virtual key of the key that types `c` on a US keyboard, or 0; with
 * `shift`, whether that key needs Shift for `c`. Punctuation gets the
 * VK_OEM_* code Windows assigns for the active layout (Dvorak's ; key is
 * VK_OEM_1), so callers match it by character, not by key position. */
static uint32_t vk_for_char_shift(unichar c, BOOL *shift) {
    *shift = NO;
    if (c >= 'a' && c <= 'z') return (uint32_t)('A' + (c - 'a'));
    if (c >= 'A' && c <= 'Z') { *shift = YES; return (uint32_t)c; }
    if (c >= '0' && c <= '9') return (uint32_t)c;
    if (c == ' ') return PORT_VK_SPACE;
    static const char shifted_digits[] = ")!@#$%^&*(";
    for (int i = 0; i < 10; i++)
        if (c == (unichar)shifted_digits[i]) { *shift = YES; return (uint32_t)('0' + i); }
    static const struct { char plain, shifted; uint8_t vk; } oem[] = {
        { ';', ':', 0xBA },  /* VK_OEM_1 */
        { '=', '+', 0xBB },  /* VK_OEM_PLUS */
        { ',', '<', 0xBC },  /* VK_OEM_COMMA */
        { '-', '_', 0xBD },  /* VK_OEM_MINUS */
        { '.', '>', 0xBE },  /* VK_OEM_PERIOD */
        { '/', '?', 0xBF },  /* VK_OEM_2 */
        { '`', '~', 0xC0 },  /* VK_OEM_3 */
        { '[', '{', 0xDB },  /* VK_OEM_4 */
        { '\\', '|', 0xDC }, /* VK_OEM_5 */
        { ']', '}', 0xDD },  /* VK_OEM_6 */
        { '\'', '"', 0xDE }, /* VK_OEM_7 */
    };
    for (size_t i = 0; i < sizeof oem / sizeof oem[0]; i++) {
        if (c == (unichar)oem[i].plain) return oem[i].vk;
        if (c == (unichar)oem[i].shifted) { *shift = YES; return oem[i].vk; }
    }
    return 0;
}

/* The key for `c`, Shift or not: both the plain and the shifted character,
 * since Shift may change between key down and key up. */
static uint32_t vk_for_char(unichar c) {
    BOOL shift;
    return vk_for_char_shift(c, &shift);
}

static uint32_t vk_for_event(NSEvent *ev) {
    switch (ev.keyCode) {
        case 36: return PORT_VK_RETURN;
        case 48: return PORT_VK_TAB;
        case 49: return PORT_VK_SPACE;
        case 51: return PORT_VK_BACK;       /* delete = backspace */
        case 53: return PORT_VK_ESCAPE;
        case 56: case 60: return PORT_VK_SHIFT;
        case 59: case 62: return PORT_VK_CONTROL;
        case 58: case 61: return PORT_VK_MENU;   /* option = Alt */
        case 116: return PORT_VK_PRIOR;          /* page up */
        case 121: return PORT_VK_NEXT;           /* page down */
        case 115: return PORT_VK_HOME;
        case 119: return PORT_VK_END;
        case 123: return PORT_VK_LEFT;
        case 124: return PORT_VK_RIGHT;
        case 125: return PORT_VK_DOWN;
        case 126: return PORT_VK_UP;
        case 117: return PORT_VK_DELETE;
        /* F1..F12 (VK_F1 = 0x70; the pause menu pages switch with F1/F2).
         * macOS key codes are not in order. On Apple keyboards the top row
         * sends these only with fn held, or with "Use F1, F2, etc. keys as
         * standard function keys" turned on. */
        case 122: return PORT_VK_F1;
        case 120: return PORT_VK_F1 + 1;
        case 99:  return PORT_VK_F1 + 2;
        case 118: return PORT_VK_F1 + 3;
        case 96:  return PORT_VK_F1 + 4;
        case 97:  return PORT_VK_F1 + 5;
        case 98:  return PORT_VK_F1 + 6;
        case 100: return PORT_VK_F1 + 7;
        case 101: return PORT_VK_F1 + 8;
        case 109: return PORT_VK_F1 + 9;
        case 103: return PORT_VK_F1 + 10;
        case 111: return PORT_VK_F1 + 11;
        default: break;
    }
    /* The key's character with no modifiers, in the active layout. Not
     * charactersIgnoringModifiers: that still applies Shift, so Shift+2 gave
     * '@', which maps to no virtual key, and the press was dropped. */
    NSString *s = [ev charactersByApplyingModifiers:0];
    if (s.length > 0) {
        unichar c = [s characterAtIndex:0];
        if (c == ' ') return 0;   /* the space bar is matched by key code above */
        return vk_for_char(c);
    }
    return 0;
}

/* The character a key-down types with the active layout and modifiers, as
 * Windows-1252 (equal to Unicode for 0x20..0x7E and 0xA0..0xFF), or 0 for
 * control keys and characters outside that range. */
static uint32_t typed_char_for_event(NSEvent *ev) {
    NSString *s = ev.characters;
    if (s.length != 1) return 0;
    unichar c = [s characterAtIndex:0];
    if ((c >= 0x20 && c <= 0x7E) || (c >= 0xA0 && c <= 0xFF)) return c;
    return 0;
}

/* --- Edit > Paste: the clipboard typed into the game ------------------- */
/* The game has no clipboard of its own, so pasted text is typed the way a
 * player types it. The game's text fields read the keyboard by polling
 * DirectInput's key state once a frame (about 33 ms), with Shift giving
 * capitals, so each character is pressed like a real key: Shift held first
 * when the character needs it, the key (with its character, GU_INPUT_TEXT,
 * for WM_CHAR) held across a few frames, then released with a gap before the
 * next, so a doubled letter is two presses. A press and release posted
 * together were missed, and capitals came out small. Only characters the
 * game's fields can take (printable ASCII) are typed; the text stops at the
 * first line break, so a pasted line never also presses Enter. Main thread
 * only. */
#define PASTE_SHIFT_LEAD 0.05   /* Shift down before the key */
#define PASTE_HOLD 0.10         /* key held */
#define PASTE_GAP 0.07          /* all keys up before the next character */
#define PASTE_MAX 256
static unsigned g_paste_generation;

static void paste_after(double seconds, dispatch_block_t step) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(seconds * NSEC_PER_SEC)), dispatch_get_main_queue(), step);
}

static void paste_type(NSString *text, NSUInteger index, unsigned generation) {
    if (generation != g_paste_generation || index >= text.length) { [text release]; return; }
    unichar c = [text characterAtIndex:index];
    BOOL shift;
    uint32_t vk = vk_for_char_shift(c, &shift);
    if (!vk) { paste_type(text, index + 1, generation); return; }
    if (shift) port_post_host_input(PORT_GU_INPUT_KEY_DOWN, 0, 0, PORT_VK_SHIFT);
    paste_after(shift ? PASTE_SHIFT_LEAD : 0, ^{
        port_post_host_input(PORT_GU_INPUT_TEXT, vk, 0, c);
        port_post_host_input(PORT_GU_INPUT_KEY_DOWN, 0, 0, vk);
        paste_after(PASTE_HOLD, ^{
            port_post_host_input(PORT_GU_INPUT_KEY_UP, 0, 0, vk);
            if (shift) port_post_host_input(PORT_GU_INPUT_KEY_UP, 0, 0, PORT_VK_SHIFT);
            paste_after(PASTE_GAP, ^{ paste_type(text, index + 1, generation); });
        });
    });
}

/* The clipboard's text up to its first line break, or nil. */
static NSString *paste_text(void) {
    NSString *text = [[NSPasteboard generalPasteboard] stringForType:NSPasteboardTypeString];
    if (!text.length) return nil;
    NSRange line_end = [text rangeOfCharacterFromSet:[NSCharacterSet newlineCharacterSet]];
    if (line_end.location != NSNotFound) text = [text substringToIndex:line_end.location];
    if (text.length > PASTE_MAX) text = [text substringToIndex:PASTE_MAX];
    return text.length ? text : nil;
}

/* Command shortcuts belong to the menu bar, not to the game. */
static BOOL is_app_shortcut(NSEvent *ev) {
    return (ev.modifierFlags & NSEventModifierFlagCommand) != 0;
}

@interface GameView : GameSurfaceView
@end
@implementation GameView
- (BOOL)acceptsFirstResponder { return YES; }
- (void)keyDown:(NSEvent *)ev {
    if (is_app_shortcut(ev)) return;
    autopilot_stop();                   /* the player takes over */
    [NSCursor setHiddenUntilMouseMoves:YES];
    uint32_t vk = vk_for_event(ev);
    if (!vk) return;
    uint32_t typed = typed_char_for_event(ev);
    if (typed) port_post_host_input(PORT_GU_INPUT_TEXT, vk, 0, typed);
    port_post_host_input(PORT_GU_INPUT_KEY_DOWN, 0, 0, vk);
}
- (void)keyUp:(NSEvent *)ev {
    uint32_t vk = vk_for_event(ev);
    if (vk) port_post_host_input(PORT_GU_INPUT_KEY_UP, 0, 0, vk);
}
- (void)paste:(id)sender {
    (void)sender;
    NSString *text = paste_text();
    if (!text) return;
    autopilot_stop();
    paste_type([text copy], 0, ++g_paste_generation);   /* a new paste replaces one still being typed */
}
- (BOOL)validateMenuItem:(NSMenuItem *)item {
    if (item.action == @selector(paste:)) return paste_text() != nil;
    return YES;
}
/* Shift, Control and Option never arrive as keyDown/keyUp: macOS reports
 * them as a change of the modifier flags. */
- (void)flagsChanged:(NSEvent *)ev {
    NSEventModifierFlags flag;
    switch (ev.keyCode) {
        case 56: case 60: flag = NSEventModifierFlagShift; break;
        case 59: case 62: flag = NSEventModifierFlagControl; break;
        case 58: case 61: flag = NSEventModifierFlagOption; break;
        default: return;
    }
    uint32_t vk = vk_for_event(ev);
    if (!vk) return;
    BOOL down = (ev.modifierFlags & flag) != 0;
    if (down) autopilot_stop();
    port_post_host_input(down ? PORT_GU_INPUT_KEY_DOWN : PORT_GU_INPUT_KEY_UP, 0, 0, vk);
}
@end

/* --- menu bar ------------------------------------------------------------ */
static NSMenuItem *menu_item(NSString *title, SEL action, NSString *key,
                             NSEventModifierFlags modifiers) {
    NSMenuItem *item = [[[NSMenuItem alloc] initWithTitle:title action:action
                                            keyEquivalent:key] autorelease];
    item.keyEquivalentModifierMask = modifiers;
    return item;
}

static NSMenu *submenu(NSMenu *bar, NSString *title) {
    NSMenuItem *holder = [[[NSMenuItem alloc] initWithTitle:title action:NULL
                                              keyEquivalent:@""] autorelease];
    NSMenu *menu = [[[NSMenu alloc] initWithTitle:title] autorelease];
    holder.submenu = menu;
    [bar addItem:holder];
    return menu;
}

/* Application, Edit, View and Window menus with the standard macOS shortcuts. The
 * View menu's full-screen item goes to the key window (toggleFullScreen:). */
static void install_main_menu(NSString *appName) {
    const NSEventModifierFlags cmd = NSEventModifierFlagCommand;
    NSMenu *bar = [[[NSMenu alloc] init] autorelease];

    NSMenu *app = submenu(bar, appName);
    [app addItem:menu_item([@"About " stringByAppendingString:appName],
                           @selector(orderFrontStandardAboutPanel:), @"", 0)];
    [app addItem:[NSMenuItem separatorItem]];
    [app addItem:menu_item([@"Hide " stringByAppendingString:appName], @selector(hide:), @"h", cmd)];
    [app addItem:menu_item(@"Hide Others", @selector(hideOtherApplications:), @"h",
                           cmd | NSEventModifierFlagOption)];
    [app addItem:menu_item(@"Show All", @selector(unhideAllApplications:), @"", 0)];
    [app addItem:[NSMenuItem separatorItem]];
    [app addItem:menu_item([@"Quit " stringByAppendingString:appName], @selector(terminate:), @"q", cmd)];

    /* Edit: the launcher's text fields handle all four; over the game only
     * Paste has a target (GameView types the clipboard), so the others are
     * greyed out there. */
    NSMenu *edit = submenu(bar, @"Edit");
    [edit addItem:menu_item(@"Cut", @selector(cut:), @"x", cmd)];
    [edit addItem:menu_item(@"Copy", @selector(copy:), @"c", cmd)];
    [edit addItem:menu_item(@"Paste", @selector(paste:), @"v", cmd)];
    [edit addItem:menu_item(@"Select All", @selector(selectAll:), @"a", cmd)];

    NSMenu *view = submenu(bar, @"View");
    [view addItem:menu_item(@"Enter Full Screen", @selector(toggleFullScreen:), @"f",
                            cmd | NSEventModifierFlagControl)];

    NSMenu *window = submenu(bar, @"Window");
    [window addItem:menu_item(@"Minimize", @selector(performMiniaturize:), @"m", cmd)];
    [window addItem:menu_item(@"Zoom", @selector(performZoom:), @"", 0)];
    [window addItem:[NSMenuItem separatorItem]];
    [window addItem:menu_item(@"Bring All to Front", @selector(arrangeInFront:), @"", 0)];

    NSApp.mainMenu = bar;
    NSApp.windowsMenu = window;
}

/* --- display ------------------------------------------------------------- */
/* Game thread, after CreateDevice/Reset: the resolution chosen in the game's
 * options. The window follows its aspect ratio. */
static void backbuffer_changed(void *context, int width, int height) {
    GameWindowController *controller = (GameWindowController *)context;
    dispatch_async(dispatch_get_main_queue(), ^{
        [controller setGameResolution:NSMakeSize(width, height)];
    });
}

/* The resolutions the game's options offer: the screen's size in pixels and
 * in points, and the common sizes that fit on it. */
/* The game sees `area` (points: the screen, or this copy's tile) as the
 * desktop, so a new profile starts at a size that fills it. */
static void offer_display_modes(NSSize area, CGFloat scale) {
    static uint32_t sizes[2 * MAX_DISPLAY_MODES];
    NSSize desktop = NSZeroSize;
    uint32_t count = GameDisplayModes(area, scale, sizes, MAX_DISPLAY_MODES, &desktop);
    port_set_display_modes((int)desktop.width, (int)desktop.height, sizes, (int)count);
    fprintf(stderr, "PORT_NOTE display %.0fx%.0f, %u resolutions offered\n",
            desktop.width, desktop.height, count);
}

@interface AppDelegate : NSObject <NSApplicationDelegate>
@property(retain) GameWindowController *windowController;
@property(copy) NSString *gameRoot;
@property(copy) NSString *userRoot;
@property(copy) NSString *nlsPath;
@property(assign) BOOL autoEnter;       /* --auto-enter: press Enter for the player */
@property(assign) int fullScreen;        /* 1 / 0 from the command line, -1: as last time */
@property(assign) unsigned padSlot;      /* --pad: which controller this copy reads, 0 = none */
@property(assign) unsigned tileIndex;    /* --tile i/n: this copy's part of the screen, 0 = none */
@property(assign) unsigned tileCount;
@end
@implementation AppDelegate
- (void)applicationDidFinishLaunching:(NSNotification *)note {
    NSString *title = @"Burnout Paradise (macOS port)";
    install_main_menu(@"Burnout Paradise");

    GameView *view = [[[GameView alloc] initWithFrame:NSMakeRect(0, 0, 1280, 720)] autorelease];
    NSScreen *screen = NSScreen.mainScreen;
    if (self.tileIndex) {
        NSRect tile = GameTileFrame(screen, self.tileIndex, self.tileCount);
        title = [NSString stringWithFormat:@"%@ - player %u", title, self.tileIndex];
        self.windowController = [[[GameWindowController alloc] initWithView:view title:title
                                                                  tileFrame:tile] autorelease];
        /* Tiles cover the menu bar and Dock: both hide while a copy is in
         * front and show when the pointer reaches them. */
        NSApp.presentationOptions = NSApplicationPresentationAutoHideMenuBar |
                                    NSApplicationPresentationAutoHideDock;
        [self.windowController showWindowInFullScreen:NO];
        offer_display_modes(tile.size, screen.backingScaleFactor);
    } else {
        self.windowController = [[[GameWindowController alloc] initWithView:view title:title] autorelease];
        BOOL fullScreen = self.fullScreen >= 0 ? self.fullScreen != 0 : GameWindowPrefersFullScreen();
        [self.windowController showWindowInFullScreen:fullScreen];
        screen = self.windowController.window.screen ?: screen;
        offer_display_modes(screen.frame.size, screen.backingScaleFactor);
    }
    port_set_backbuffer_listener(backbuffer_changed, self.windowController);

    /* The window record is only stored by the image; hand it over before the
     * game thread exists so Direct3D never sees a missing window. The view
     * keeps its size current from now on. */
    MacNativeWindow *record = view.nativeWindow;
    port_set_native_window(record, record->width, record->height);

    /* The game thread reads these after we return, and UTF8String buffers
     * only live as long as the current autorelease pool: keep own copies. */
    static HostArgs args;
    args = (HostArgs){
        strdup(self.gameRoot.UTF8String), strdup(self.userRoot.UTF8String),
        self.nlsPath.length ? strdup(self.nlsPath.UTF8String) : NULL };
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, PORT_GAME_THREAD_STACK);
    pthread_t th;
    pthread_create(&th, &attr, game_thread, &args);
    pthread_attr_destroy(&attr);
    if (self.autoEnter) autopilot_start();
    mac_gamepad_start(self.padSlot);
    mac_game_mode_begin();
}
- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)app {
    return YES;
}
- (void)applicationWillTerminate:(NSNotification *)note {
    port_post_host_input(PORT_GU_INPUT_CLOSE, 0, 0, 0);
}
@end

/* The DXVK d3d9 library ships next to the executable; PORT_DXVK_D3D9 (read by
 * runtime/d3d9_thunk.cpp) overrides it. A self-contained app also carries
 * MoltenVK in Contents/Frameworks: loading it here by full path makes DXVK's
 * later dlopen("libMoltenVK.dylib") resolve to this copy, not Homebrew's. */
static void use_bundled_libraries(const char *argv0) {
    char exe[PATH_MAX], path[PATH_MAX + 64];
    if (!realpath(argv0, exe)) return;
    char *slash = strrchr(exe, '/');
    if (!slash) return;
    *slash = 0;
    snprintf(path, sizeof path, "%s/../Frameworks/libMoltenVK.dylib", exe);
    if (access(path, R_OK) == 0 && !dlopen(path, RTLD_NOW | RTLD_GLOBAL))
        fprintf(stderr, "PORT_NOTE bundled MoltenVK did not load: %s\n", dlerror());
    if (getenv("PORT_DXVK_D3D9")) return;
    snprintf(path, sizeof path, "%s/libdxvk_d3d9.dylib", exe);
    if (access(path, R_OK) == 0) setenv("PORT_DXVK_D3D9", path, 1);
}

/* --- things the user did not pass on the command line ------------------- */
static NSString *const kGameFolderKey = @"GameFolder";

static BOOL is_game_folder(NSString *dir) {
    return LauncherIsGameFolder(dir);
}

/* PORT_GAME_FOLDER (how RecompLauncher passes the player's folder), else the
 * game files inside the app (Contents/Resources/game, put there by
 * macos/package-app.sh or the launcher), or nil. */
static NSString *bundled_game_folder(void) {
    return GameInstall.gameFolder;
}

/* The game files inside the app (Contents/Resources/game, put there by
 * macos/package-app.sh), else the folder chosen last time, else a folder
 * picker. nil if the user cancels. */
static NSString *choose_game_folder(void) {
    NSString *bundled = bundled_game_folder();
    if (bundled) return bundled;

    NSUserDefaults *defaults = [NSUserDefaults standardUserDefaults];
    NSString *saved = [defaults stringForKey:kGameFolderKey];
    if (is_game_folder(saved)) return saved;

    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.canChooseDirectories = YES;
    panel.canChooseFiles = NO;
    panel.allowsMultipleSelection = NO;
    panel.message = @"Choose the folder that contains BurnoutParadise.exe";
    panel.prompt = @"Choose";
    [NSApp activateIgnoringOtherApps:YES];
    while ([panel runModal] == NSModalResponseOK) {
        NSString *dir = panel.URL.path;
        if (is_game_folder(dir)) {
            [defaults setObject:dir forKey:kGameFolderKey];
            return dir;
        }
        NSAlert *alert = [[NSAlert alloc] init];
        alert.messageText = @"BurnoutParadise.exe is not in that folder";
        alert.informativeText = @"Choose the game's install folder.";
        [alert runModal];
    }
    return nil;
}

/* The runtime needs c_1252.nls and sortdefault.nls from the same folder. */
static BOOL is_nls_folder(NSString *dir) {
    NSFileManager *fm = [NSFileManager defaultManager];
    return [fm isReadableFileAtPath:[dir stringByAppendingPathComponent:@"c_1252.nls"]] &&
           [fm isReadableFileAtPath:[dir stringByAppendingPathComponent:@"sortdefault.nls"]];
}

/* Path of c_1252.nls: next to the program (the app bundle's Resources/nls, or
 * nls/ beside a bare executable), then the user folder, then a Wine install.
 * nil if none has both tables. */
static NSString *find_nls(NSString *userRoot) {
    NSArray<NSString *> *folders = @[
        [[NSBundle mainBundle].resourcePath stringByAppendingPathComponent:@"nls"],
        [userRoot stringByAppendingPathComponent:@"nls"],
        @"/Applications/CrossOver.app/Contents/SharedSupport/CrossOver/share/wine/nls",
        @"/Applications/Wine Stable.app/Contents/Resources/wine/share/wine/nls",
        @"/Applications/Wine Devel.app/Contents/Resources/wine/share/wine/nls",
        @"/Applications/Wine Staging.app/Contents/Resources/wine/share/wine/nls",
        @"/opt/homebrew/share/wine/nls",
        @"/usr/local/share/wine/nls",
    ];
    for (NSString *dir in folders)
        if (is_nls_folder(dir)) return [dir stringByAppendingPathComponent:@"c_1252.nls"];
    return nil;
}

/* PORT_NLS, the path of c_1252.nls (how RecompLauncher passes the one the
 * player picked), when that file is there; else NULL. */
static const char *nls_from_environment(void) {
    const char *path = getenv("PORT_NLS");
    return path && *path && access(path, R_OK) == 0 ? path : NULL;
}

/* Online play: the server comes from --online-server, PORT_ONLINE_SERVER, the
 * OnlineServer user default (`defaults write dev.plum.burnoutport.macos
 * OnlineServer <host>`), else LauncherPublicServer. "off" in any of them
 * keeps the game offline. A public server is reached through the TLS proxy
 * (mac_tunnel.h), whose loopback port the runtime finds in
 * PORT_ONLINE_TUNNEL; a local development server needs none. */
static void start_online_tunnel(void) {
    if (!getenv("PORT_ONLINE_SERVER")) {
        NSString *server = [[NSUserDefaults standardUserDefaults] stringForKey:@"OnlineServer"];
        setenv("PORT_ONLINE_SERVER", (server.length ? server : LauncherPublicServer).UTF8String, 1);
    }
    if (!strcasecmp(getenv("PORT_ONLINE_SERVER"), "off")) {
        unsetenv("PORT_ONLINE_SERVER");
        fprintf(stderr, "PORT_NOTE online play off\n");
        return;
    }
    if (!port_online_server() || port_online_plaintext_allowed()) return;
    uint16_t port = mac_tunnel_start(port_online_server(), port_online_server_port(), getenv("PORT_ONLINE_CA"));
    if (!port) {
        fprintf(stderr, "PORT_NOTE the TLS tunnel did not start; online play is unavailable\n");
        return;
    }
    char value[8];
    snprintf(value, sizeof value, "%u", port);
    setenv("PORT_ONLINE_TUNNEL", value, 1);
}

/* Started from Finder there is no terminal: keep the log with the user data. */
static void log_to_file_without_terminal(const char *user) {
    if (isatty(STDERR_FILENO)) return;
    char path[1100];
    snprintf(path, sizeof path, "%s/port.log", user);
    if (freopen(path, "w", stderr)) setvbuf(stderr, NULL, _IOLBF, 0);
}

/* --tile: "i/n", 1 <= i <= n <= GAME_TILE_MAX. */
static int parse_tile(const char *text, unsigned *index, unsigned *count) {
    unsigned i = 0, n = 0;
    char extra;
    if (sscanf(text, "%u/%u%c", &i, &n, &extra) != 2) return 0;
    if (n < 1 || n > GAME_TILE_MAX || i < 1 || i > n) return 0;
    *index = i;
    *count = n;
    return 1;
}

/* --pad: "off" or 1..8 (the n-th controller connected). */
static int parse_pad_slot(const char *text, unsigned *slot) {
    if (!strcmp(text, "off")) { *slot = 0; return 1; }
    char *end = NULL;
    long n = strtol(text, &end, 10);
    if (end == text || *end || n < 1 || n > 8) return 0;
    *slot = (unsigned)n;
    return 1;
}

/* What the launcher decided for this process. */
typedef struct {
    const char *game;
    int skip_intro;
    int full_screen;
    unsigned pad_slot;
} SingleGame;

static void alert(NSString *message, NSString *detail) {
    NSAlert *box = [[[NSAlert alloc] init] autorelease];
    box.messageText = message;
    box.informativeText = detail;
    [NSApp activateIgnoringOtherApps:YES];
    [box runModal];
}

/* Started without options: show the launcher (unless turned off; Option
 * shows it anyway), write the graphics for the chosen player count, then
 * either start split screen and return its exit status, or fill `game` for
 * a single game in this process and return -1. */
static int run_launcher(SingleGame *game) {
    LauncherSettings *settings = [[[LauncherSettings alloc] initWithDefaults:NSUserDefaults.standardUserDefaults] autorelease];
    BOOL ready = bundled_game_folder() != nil;
    BOOL option_held = (NSEvent.modifierFlags & NSEventModifierFlagOption) != 0;
    BOOL new_logins = NO;
    BOOL split = settings.lastPlayedSplitScreen;
    if (settings.showAtStart || option_held || !ready) {
        install_main_menu(@"Burnout Paradise");   /* Edit menu: copy and paste in the fields */
        LauncherWindowController *launcher =
            [[[LauncherWindowController alloc] initWithSettings:settings] autorelease];
        LauncherChoice choice = [launcher runModal];
        if (choice == LauncherChoiceQuit) return 0;
        split = choice == LauncherChoicePlaySplitScreen;
        new_logins = launcher.newLogins;
    }
    NSString *folder = bundled_game_folder();

    NSError *error = nil;
    NSUInteger players = split ? settings.splitPlayerCount : 1;
    if (!LauncherWriteGraphics(settings, players, &error))
        fprintf(stderr, "PORT_NOTE launcher: graphics settings not written: %s\n", error.localizedDescription.UTF8String);

    if (split) {
        SplitScreenLaunch *launch = [[[SplitScreenLaunch alloc] initWithSettings:settings gameFolder:folder
                                                                       executable:NSBundle.mainBundle.executablePath] autorelease];
        launch.newLogins = new_logins;
        if (![launch start:&error]) {
            alert(@"Split screen did not start", error.localizedDescription);
            return 1;
        }
        fprintf(stderr, "PORT_NOTE launcher: %lu players started, log %s\n", (unsigned long)players,
                launch.logPath.UTF8String);
        return 0;
    }

    game->game = strdup(folder.fileSystemRepresentation);
    game->skip_intro = settings.skipIntro;
    game->full_screen = settings.windowMode == LauncherWindowModeWindow ? 0
                      : settings.windowMode == LauncherWindowModeFullScreen ? 1 : -1;
    game->pad_slot = (unsigned)settings.padSlot;
    if (settings.clearMusic) setenv("PORT_MUSIC_CLEAR", "1", 1);
    if (settings.noPaintShops) setenv("PORT_NO_PAINT_SHOPS", "1", 1);
    if (settings.keepSpeedDriveThroughs) setenv("PORT_KEEP_SPEED_DRIVE_THROUGHS", "1", 1);
    if (settings.noDriveThroughSlowmo) setenv("PORT_NO_DRIVE_THROUGH_SLOWMO", "1", 1);
    if (settings.trafficPercent != LAUNCHER_DEFAULT_TRAFFIC_PERCENT)
        setenv("PORT_TRAFFIC_PERCENT", @(settings.trafficPercent).stringValue.UTF8String, 1);
    if (settings.trafficNearby) setenv("PORT_TRAFFIC_NEARBY", "1", 1);
    if (settings.trafficClose) setenv("PORT_TRAFFIC_CLOSE", "1", 1);
    setenv("PORT_ONLINE_SERVER", settings.serverArgument.UTF8String, 1);
    return -1;
}

int main(int argc, char **argv) {
    const char *game = NULL, *user = NULL, *nls = NULL;
    int skip_intro = 0, auto_enter = 0, full_screen = -1;
    unsigned pad_slot = 1, tile_index = 0, tile_count = 0;
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--game") && i + 1 < argc) game = argv[++i];
        else if (!strcmp(argv[i], "--user") && i + 1 < argc) user = argv[++i];
        else if (!strcmp(argv[i], "--nls") && i + 1 < argc) nls = argv[++i];
        else if (!strcmp(argv[i], "--skip-intro")) skip_intro = 1;
        else if (!strcmp(argv[i], "--auto-enter")) auto_enter = 1;
        else if (!strcmp(argv[i], "--fullscreen")) full_screen = 1;
        else if (!strcmp(argv[i], "--windowed")) full_screen = 0;
        else if (!strcmp(argv[i], "--online-server") && i + 1 < argc) setenv("PORT_ONLINE_SERVER", argv[++i], 1);
        else if (!strcmp(argv[i], "--pad") && i + 1 < argc && parse_pad_slot(argv[i + 1], &pad_slot)) i++;
        else if (!strcmp(argv[i], "--tile") && i + 1 < argc && parse_tile(argv[i + 1], &tile_index, &tile_count)) i++;
        else if (!strcmp(argv[i], "--mute")) setenv("PORT_AUDIO_MUTE", "1", 1);
        else if (!strcmp(argv[i], "--music-off")) setenv("PORT_MUSIC_OFF", "1", 1);
        else if (!strcmp(argv[i], "--tips-off")) setenv("PORT_TIPS_OFF", "1", 1);
        else if (!strcmp(argv[i], "--clear-music")) setenv("PORT_MUSIC_CLEAR", "1", 1);
        else if (!strcmp(argv[i], "--no-paint-shops")) setenv("PORT_NO_PAINT_SHOPS", "1", 1);
        else if (!strcmp(argv[i], "--keep-speed-drive-throughs")) setenv("PORT_KEEP_SPEED_DRIVE_THROUGHS", "1", 1);
        else if (!strcmp(argv[i], "--no-drive-through-slowmo")) setenv("PORT_NO_DRIVE_THROUGH_SLOWMO", "1", 1);
        else if (!strcmp(argv[i], "--traffic") && i + 1 < argc) setenv("PORT_TRAFFIC_PERCENT", argv[++i], 1);
        else if (!strcmp(argv[i], "--traffic-nearby")) setenv("PORT_TRAFFIC_NEARBY", "1", 1);
        else if (!strcmp(argv[i], "--traffic-close")) setenv("PORT_TRAFFIC_CLOSE", "1", 1);
        else {
            fprintf(stderr, "usage: %s [--game <game folder>] [--user <dir>] [--nls <c_1252.nls>] [--skip-intro] [--auto-enter] [--fullscreen | --windowed] [--online-server <host>[:<port>] | off] [--pad <1-8> | off] [--tile <i>/<n>] [--mute] [--music-off] [--tips-off] [--clear-music] [--no-paint-shops] [--keep-speed-drive-throughs] [--no-drive-through-slowmo] [--traffic <0-1000>] [--traffic-nearby] [--traffic-close]\n", argv[0]);
            return 2;
        }
    }
    if (argc == 1) {
        /* The launcher needs the application object; creating it here is
         * what [NSApplication sharedApplication] below would do anyway. */
        @autoreleasepool {
            [[NSApplication sharedApplication] setActivationPolicy:NSApplicationActivationPolicyRegular];
            SingleGame chosen = { NULL, 0, -1, 1 };
            int status = run_launcher(&chosen);
            if (status >= 0) return status;
            game = chosen.game;
            skip_intro = chosen.skip_intro;
            full_screen = chosen.full_screen;
            pad_slot = chosen.pad_slot;
        }
    }
    /* Started from RecompLauncher's Big Picture mode: full screen unless
     * told otherwise. */
    if (full_screen < 0 && mac_recomplauncher_big_picture()) full_screen = 1;
    /* RecompLauncher's data folder, which it moves and backs up with the
     * game, wins over the usual per-user place. */
    if (!user) user = mac_recomplauncher_data();
    if (!user) {
        static char default_user[1024];
        const char *home = getenv("HOME");
        snprintf(default_user, sizeof default_user, "%s/Library/Application Support/BurnoutPR",
                 home ? home : ".");
        mkdir(default_user, 0755);
        user = default_user;
    }
    log_to_file_without_terminal(user);
    setenv("PORT_USER_ROOT", user, 1);
    /* When the runtime stops the game (an unimplemented API, a fault) it
     * writes the details here as well as to stderr, so a run started from a
     * terminal still leaves a record. An explicit PORT_TRAP_DETAIL wins. */
    {
        static char trap_detail[1100];
        snprintf(trap_detail, sizeof trap_detail, "%s/port-trap-detail.txt", user);
        setenv("PORT_TRAP_DETAIL", trap_detail, 0);
    }
    /* --skip-intro: no logo videos, no city tour (runtime, PORT_SKIP_INTRO).
     * --auto-enter: the start screens confirmed automatically, for unattended
     * tests (autopilot_start). */
    if (skip_intro) setenv("PORT_SKIP_INTRO", "1", 1);
    setenv("DXVK_WSI_DRIVER", "macOS", 1);
    /* Keep DXVK's shader cache with this app's data, not in the shared
     * ~/.cache/dxvk that every DXVK program on the machine uses. */
    {
        static char shader_cache[1100];
        snprintf(shader_cache, sizeof shader_cache, "%s/dxvk_cache", user);
        mkdir(shader_cache, 0755);
        setenv("DXVK_SHADER_CACHE_PATH", shader_cache, 0);
    }
    use_bundled_libraries(argv[0]);
    start_online_tunnel();

    @autoreleasepool {
        NSApplication *app = [NSApplication sharedApplication];
        [app setActivationPolicy:NSApplicationActivationPolicyRegular];
        AppDelegate *delegate = [[AppDelegate alloc] init];
        delegate.userRoot = [NSString stringWithUTF8String:user];
        delegate.autoEnter = auto_enter != 0;
        delegate.fullScreen = full_screen;
        delegate.padSlot = pad_slot;
        delegate.tileIndex = tile_index;
        delegate.tileCount = tile_count;
        delegate.gameRoot = game ? [NSString stringWithUTF8String:game] : choose_game_folder();
        if (!delegate.gameRoot) { fprintf(stderr, "no game folder chosen\n"); return 2; }
        if (!nls) nls = nls_from_environment();
        delegate.nlsPath = nls ? [NSString stringWithUTF8String:nls] : find_nls(delegate.userRoot);
        if (delegate.nlsPath) fprintf(stderr, "PORT_NOTE NLS tables: %s\n", delegate.nlsPath.UTF8String);
        else fprintf(stderr, "PORT_NOTE no c_1252.nls + sortdefault.nls found; pass --nls or put both in %s/nls\n", user);
        app.delegate = delegate;
        [app activateIgnoringOtherApps:YES];
        [app run];
    }
    return 0;
}

/*
 * macOS host for the Burnout Paradise: The Ultimate Box port (lazy JIT image).
 *
 * Runs port_entry_ex(game_root, user_root, nls) on its own pthread with the
 * 16 MiB host stack required by the runtime, drives an NSWindow + CAMetalLayer
 * (handed to the image through port_set_native_window as the macOS WSI
 * stand-in), translates keyboard events into Win32 VK codes for
 * port_post_host_input, and owns the NSApplication run loop.
 *
 * No game code, no assets and no license data live in this file.
 */
#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#import <Metal/Metal.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <sys/stat.h>
#include <limits.h>
#include <unistd.h>

#include "port_host_api.h"

/* --- image entry points (linked into the same binary) ------------------- */
extern int port_entry_ex(const char *game_root, const char *user_root,
                         const char *nls_path);
extern int port_set_native_window(void *window, int width, int height);
extern int port_post_host_input(uint32_t type, uint32_t x, uint32_t y,
                                uint32_t code);

/* --- macOS WSI stand-in (mirrors DXVK include/native/macos/native_window.h) */
typedef struct mac_native_window {
    void *metal_layer;      /* CAMetalLayer* */
    int32_t width;
    int32_t height;
    int32_t format;
} mac_native_window;

static mac_native_window g_window;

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

/* --- --skip-intro: confirm the start screens for the player --------------- */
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
    fprintf(stderr, "PORT_NOTE --skip-intro: automatic Enter presses stopped\n");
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
    NSString *s = ev.charactersIgnoringModifiers;
    if (s.length > 0) {
        unichar c = [s characterAtIndex:0];
        if (c >= 'a' && c <= 'z') return (uint32_t)('A' + (c - 'a'));
        if (c >= 'A' && c <= 'Z') return (uint32_t)c;
        if (c >= '0' && c <= '9') return (uint32_t)c;
    }
    return 0;
}

@interface GameView : NSView
@end
@implementation GameView
- (BOOL)acceptsFirstResponder { return YES; }
- (void)keyDown:(NSEvent *)ev {
    autopilot_stop();                   /* the player takes over */
    uint32_t vk = vk_for_event(ev);
    if (vk) port_post_host_input(PORT_GU_INPUT_KEY_DOWN, 0, 0, vk);
}
- (void)keyUp:(NSEvent *)ev {
    uint32_t vk = vk_for_event(ev);
    if (vk) port_post_host_input(PORT_GU_INPUT_KEY_UP, 0, 0, vk);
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

@interface AppDelegate : NSObject <NSApplicationDelegate>
@property(assign) NSWindow *window;
@property(assign) CAMetalLayer *layer;
@property(copy) NSString *gameRoot;
@property(copy) NSString *userRoot;
@property(copy) NSString *nlsPath;
@property(assign) BOOL skipIntro;
@end
@implementation AppDelegate
- (void)applicationDidFinishLaunching:(NSNotification *)note {
    NSRect frame = NSMakeRect(0, 0, 1280, 720);
    self.window = [[NSWindow alloc]
        initWithContentRect:frame
                  styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                            NSWindowStyleMaskMiniaturizable
                    backing:NSBackingStoreBuffered
                      defer:NO];
    [self.window setTitle:@"Burnout Paradise (macOS port)"];
    [self.window center];

    GameView *view = [[GameView alloc] initWithFrame:frame];
    view.wantsLayer = YES;
    self.layer = [CAMetalLayer layer];
    self.layer.device = MTLCreateSystemDefaultDevice();
    self.layer.pixelFormat = MTLPixelFormatBGRA8Unorm;
    self.layer.framebufferOnly = YES;
    /* The game renders at the window's size in points; a Retina-scaled
     * drawable would be four times that and show the frame in one corner.
     * Scale 1 makes the drawable match, and the compositor scales it up. */
    self.layer.contentsScale = 1.0;
    self.layer.drawableSize = frame.size;
    view.layer = self.layer;
    [self.window setContentView:view];
    [self.window makeFirstResponder:view];
    [self.window makeKeyAndOrderFront:nil];

    g_window.metal_layer = (__bridge void *)self.layer;
    g_window.width = 1280;
    g_window.height = 720;
    g_window.format = 0;

    /* The window record is only stored by the image; hand it over before the
     * game thread exists so Direct3D never sees a missing window. */
    port_set_native_window(&g_window, g_window.width, g_window.height);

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
    if (self.skipIntro) autopilot_start();
}
- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)app {
    return YES;
}
- (void)applicationWillTerminate:(NSNotification *)note {
    port_post_host_input(PORT_GU_INPUT_CLOSE, 0, 0, 0);
}
@end

/* The DXVK d3d9 library ships next to the executable; PORT_DXVK_D3D9 (read by
 * runtime/d3d9_thunk.cpp) overrides it. */
static void use_bundled_dxvk(const char *argv0) {
    if (getenv("PORT_DXVK_D3D9")) return;
    char exe[PATH_MAX], path[PATH_MAX + 32];
    if (!realpath(argv0, exe)) return;
    char *slash = strrchr(exe, '/');
    if (!slash) return;
    *slash = 0;
    snprintf(path, sizeof path, "%s/libdxvk_d3d9.dylib", exe);
    if (access(path, R_OK) == 0) setenv("PORT_DXVK_D3D9", path, 1);
}

/* --- things the user did not pass on the command line ------------------- */
static NSString *const kGameFolderKey = @"GameFolder";

static BOOL is_game_folder(NSString *dir) {
    if (!dir.length) return NO;
    NSFileManager *fm = [NSFileManager defaultManager];
    return [fm fileExistsAtPath:[dir stringByAppendingPathComponent:@"BurnoutParadise.exe"]] ||
           [fm fileExistsAtPath:[dir stringByAppendingPathComponent:@"BurnoutPR.exe"]];
}

/* The folder chosen last time, or a folder picker. nil if the user cancels. */
static NSString *choose_game_folder(void) {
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

/* Started from Finder there is no terminal: keep the log with the user data. */
static void log_to_file_without_terminal(const char *user) {
    if (isatty(STDERR_FILENO)) return;
    char path[1100];
    snprintf(path, sizeof path, "%s/port.log", user);
    if (freopen(path, "w", stderr)) setvbuf(stderr, NULL, _IOLBF, 0);
}

int main(int argc, char **argv) {
    const char *game = NULL, *user = NULL, *nls = NULL;
    int skip_intro = 0;
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--game") && i + 1 < argc) game = argv[++i];
        else if (!strcmp(argv[i], "--user") && i + 1 < argc) user = argv[++i];
        else if (!strcmp(argv[i], "--nls") && i + 1 < argc) nls = argv[++i];
        else if (!strcmp(argv[i], "--skip-intro")) skip_intro = 1;
        else {
            fprintf(stderr, "usage: %s [--game <game folder>] [--user <dir>] [--nls <c_1252.nls>] [--skip-intro]\n", argv[0]);
            return 2;
        }
    }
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
    /* --skip-intro: no logo videos, no city tour (runtime, PORT_SKIP_INTRO),
     * and the start screens confirmed automatically (autopilot_start). */
    if (skip_intro) setenv("PORT_SKIP_INTRO", "1", 1);
    setenv("DXVK_WSI_DRIVER", "Android", 1);
    /* Keep DXVK's shader cache with this app's data, not in the shared
     * ~/.cache/dxvk that every DXVK program on the machine uses. */
    {
        static char shader_cache[1100];
        snprintf(shader_cache, sizeof shader_cache, "%s/dxvk_cache", user);
        mkdir(shader_cache, 0755);
        setenv("DXVK_SHADER_CACHE_PATH", shader_cache, 0);
    }
    use_bundled_dxvk(argv[0]);

    @autoreleasepool {
        NSApplication *app = [NSApplication sharedApplication];
        [app setActivationPolicy:NSApplicationActivationPolicyRegular];
        AppDelegate *delegate = [[AppDelegate alloc] init];
        delegate.userRoot = [NSString stringWithUTF8String:user];
        delegate.skipIntro = skip_intro != 0;
        delegate.gameRoot = game ? [NSString stringWithUTF8String:game] : choose_game_folder();
        if (!delegate.gameRoot) { fprintf(stderr, "no game folder chosen\n"); return 2; }
        delegate.nlsPath = nls ? [NSString stringWithUTF8String:nls] : find_nls(delegate.userRoot);
        if (delegate.nlsPath) fprintf(stderr, "PORT_NOTE NLS tables: %s\n", delegate.nlsPath.UTF8String);
        else fprintf(stderr, "PORT_NOTE no c_1252.nls + sortdefault.nls found; pass --nls or put both in %s/nls\n", user);
        app.delegate = delegate;
        [app activateIgnoringOtherApps:YES];
        [app run];
    }
    return 0;
}

/*
 * macOS game window, see mac_game_window.h.
 *
 * Sizes: the game renders its back buffer at the resolution chosen in its
 * options; DXVK scales that into the Metal surface, whose size in pixels is the
 * surface's on-screen size times the screen's backing scale. The surface keeps
 * the back buffer's aspect ratio (black bars in full screen); in a window the
 * window itself keeps that ratio, so there are no bars.
 *
 * No game code, no assets and no license data live in this file.
 */
#import "mac_game_window.h"
#include "mac_recomplauncher.h"
#import <Metal/Metal.h>
#include <math.h>

/* --- pointer ------------------------------------------------------------ */
/* Hides the mouse pointer while it is over the game picture in the key window
 * of the active app, and shows it everywhere else: over the title bar, the
 * menu bar or Dock when they drop down over the picture, other windows, and
 * whenever the window or the app loses focus or a menu is open. The port
 * gives the game no mouse input, and the game hides its own cursor at
 * start-up (SetCursor(NULL), ShowCursor(FALSE)), so a pointer over the
 * picture only gets in the way of a controller or keyboard player.
 * [NSCursor hide] is counted: this hides at most once and undoes its own
 * hide, never anybody else's. */
@interface GamePointerHider : NSObject
- (instancetype)initWithView:(NSView *)view;
/* Shows the pointer and stops watching; call before the view leaves its window. */
- (void)invalidate;
@end

@implementation GamePointerHider {
    __weak NSView *_view;
    NSTrackingArea *_area;
    BOOL _hidden;
}

- (instancetype)initWithView:(NSView *)view {
    if (!(self = [super init])) return nil;
    _view = view;
    _area = [[NSTrackingArea alloc]
        initWithRect:NSZeroRect
             options:NSTrackingMouseEnteredAndExited | NSTrackingMouseMoved |
                     NSTrackingCursorUpdate | NSTrackingActiveInKeyWindow |
                     NSTrackingInVisibleRect
               owner:self
            userInfo:nil];
    [view addTrackingArea:_area];

    NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
    NSWindow *window = view.window;
    const struct { NSNotificationName name; SEL action; id object; } watched[] = {
        { NSWindowDidBecomeKeyNotification, @selector(update), window },
        { NSWindowDidResignKeyNotification, @selector(show), window },
        { NSWindowWillEnterFullScreenNotification, @selector(show), window },
        { NSWindowDidEnterFullScreenNotification, @selector(update), window },
        { NSWindowWillExitFullScreenNotification, @selector(show), window },
        { NSWindowDidExitFullScreenNotification, @selector(update), window },
        { NSApplicationDidBecomeActiveNotification, @selector(update), nil },
        { NSApplicationDidResignActiveNotification, @selector(show), nil },
        { NSMenuDidBeginTrackingNotification, @selector(show), nil },
        { NSMenuDidEndTrackingNotification, @selector(update), nil },
    };
    for (size_t i = 0; i < sizeof watched / sizeof watched[0]; i++)
        [center addObserver:self selector:watched[i].action name:watched[i].name
                     object:watched[i].object];
    [self update];
    return self;
}

- (void)dealloc { [self invalidate]; }

- (void)invalidate {
    [NSNotificationCenter.defaultCenter removeObserver:self];
    if (_area) [_view removeTrackingArea:_area];
    _area = nil;
    [self show];
}

- (void)mouseEntered:(NSEvent *)event { [self update]; }
- (void)mouseMoved:(NSEvent *)event { [self update]; }
- (void)cursorUpdate:(NSEvent *)event { [self update]; }
- (void)mouseExited:(NSEvent *)event { [self show]; }

/* Whether the pointer is over the picture and nothing covers it there. */
- (BOOL)pointerOverGame {
    NSView *view = _view;
    NSWindow *window = view.window;
    if (!_area || !window || !NSApp.isActive || !window.isKeyWindow || window.isMiniaturized)
        return NO;
    NSPoint point = NSEvent.mouseLocation;    /* screen coordinates */
    NSPoint local = [view convertPoint:[window convertPointFromScreen:point] fromView:nil];
    if (!NSPointInRect(local, view.visibleRect)) return NO;
    /* The full-screen title bar, the Dock, a panel, another app's window. */
    if ([NSWindow windowNumberAtPoint:point belowWindowWithWindowNumber:0] != window.windowNumber)
        return NO;
    /* In full screen and in tiles the menu bar drops down over the picture
     * when the pointer reaches the top edge of the screen. */
    NSScreen *screen = window.screen;
    if (screen) {
        CGFloat menuBar = NSStatusBar.systemStatusBar.thickness;
        if (@available(macOS 12.0, *)) menuBar = MAX(menuBar, screen.safeAreaInsets.top);
        if (point.y >= NSMaxY(screen.frame) - menuBar) return NO;
    }
    return YES;
}

- (void)update {
    if ([self pointerOverGame]) {
        if (!_hidden) [NSCursor hide];
        _hidden = YES;
    } else {
        [self show];
    }
}

- (void)show {
    if (_hidden) [NSCursor unhide];
    _hidden = NO;
}

@end

/* --- surface ------------------------------------------------------------ */
@implementation GameSurfaceView {
    MacNativeWindow _record;
    GamePointerHider *_pointerHider;
}

- (instancetype)initWithFrame:(NSRect)frame {
    if (!(self = [super initWithFrame:frame])) return nil;
    /* Layer-hosting view: a black root layer with the Metal layer inside. */
    CALayer *root = [CALayer layer];
    root.backgroundColor = NSColor.blackColor.CGColor;
    self.layer = root;
    self.wantsLayer = YES;

    _metalLayer = [CAMetalLayer layer];
    _metalLayer.device = MTLCreateSystemDefaultDevice();
    _metalLayer.pixelFormat = MTLPixelFormatBGRA8Unorm;
    _metalLayer.framebufferOnly = YES;
    _metalLayer.backgroundColor = NSColor.blackColor.CGColor;
    [root addSublayer:_metalLayer];

    _record.metal_layer = (__bridge void *)_metalLayer;
    [self layoutSurface];
    return self;
}

- (MacNativeWindow *)nativeWindow { return &_record; }

- (void)setContentAspect:(NSSize)size {
    if (NSEqualSizes(size, _contentAspect)) return;
    _contentAspect = size;
    [self layoutSurface];
}

- (void)setFrameSize:(NSSize)size {
    [super setFrameSize:size];
    [self layoutSurface];
}

- (void)viewWillMoveToWindow:(NSWindow *)window {
    [super viewWillMoveToWindow:window];
    [_pointerHider invalidate];
    _pointerHider = nil;
}

- (void)viewDidMoveToWindow {
    [super viewDidMoveToWindow];
    [self layoutSurface];
    if (self.window) _pointerHider = [[GamePointerHider alloc] initWithView:self];
}

- (void)viewDidChangeBackingProperties {
    [super viewDidChangeBackingProperties];
    [self layoutSurface];
}

/* The largest rect of the game's aspect ratio centred in the view, on whole
 * pixels so that MoltenVK's surface size (bounds x scale) is exact. */
- (NSRect)surfaceRect {
    NSRect bounds = self.bounds;
    NSRect rect = bounds;
    if (_contentAspect.width > 0 && _contentAspect.height > 0 &&
        bounds.size.width > 0 && bounds.size.height > 0) {
        CGFloat aspect = _contentAspect.width / _contentAspect.height;
        if (bounds.size.width / bounds.size.height > aspect)
            rect.size.width = bounds.size.height * aspect;
        else
            rect.size.height = bounds.size.width / aspect;
        rect.origin.x = NSMidX(bounds) - rect.size.width / 2;
        rect.origin.y = NSMidY(bounds) - rect.size.height / 2;
    }
    return [self backingAlignedRect:rect options:NSAlignAllEdgesNearest];
}

- (void)layoutSurface {
    NSScreen *screen = self.window.screen ?: NSScreen.mainScreen;
    CGFloat scale = self.window ? self.window.backingScaleFactor : screen.backingScaleFactor;
    NSRect rect = [self surfaceRect];

    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    self.layer.contentsScale = scale;
    _metalLayer.contentsScale = scale;
    _metalLayer.frame = rect;
    [CATransaction commit];

    /* DXVK reads these on the render thread at every Present; a changed size
     * makes it rebuild the swap chain at the layer's new size. */
    int32_t width = (int32_t)MAX(1, lround(rect.size.width * scale));
    int32_t height = (int32_t)MAX(1, lround(rect.size.height * scale));
    __atomic_store_n(&_record.width, width, __ATOMIC_RELEASE);
    __atomic_store_n(&_record.height, height, __ATOMIC_RELEASE);
}

@end

/* --- window ------------------------------------------------------------- */
static NSString *const kFullScreenKey = @"FullScreen";
static NSString *const kFrameAutosaveName = @"GameWindow";

BOOL GameWindowPrefersFullScreen(void) {
    return [NSUserDefaults.standardUserDefaults boolForKey:kFullScreenKey];
}

/* Borderless windows refuse key status by default; the game needs the
 * keyboard. */
@interface GameTileWindow : NSWindow
@end
@implementation GameTileWindow
- (BOOL)canBecomeKeyWindow { return YES; }
- (BOOL)canBecomeMainWindow { return YES; }
@end

NSRect GameTileFrame(NSScreen *screen, unsigned index, unsigned count) {
    if (count < 1 || count > GAME_TILE_MAX || index < 1 || index > count) return NSZeroRect;
    /* The whole screen (the menu bar and Dock hide themselves), less the
     * camera housing on screens that have one. */
    NSRect area = screen.frame;
    if (@available(macOS 12.0, *)) area.size.height -= screen.safeAreaInsets.top;
    if (count == 1) return area;
    /* Two rows: halves on top of each other for 2, else ceil(count / 2) columns. */
    unsigned rows = 2, columns = count == 2 ? 1 : (count + 1) / 2;
    CGFloat width = floor(area.size.width / columns), height = floor(area.size.height / rows);
    unsigned column = (index - 1) % columns, row = (index - 1) / columns;
    /* Cocoa: y grows upwards, row 0 is the top one. */
    CGFloat y = area.origin.y + area.size.height - (row + 1) * height;
    return NSMakeRect(area.origin.x + column * width, y, width, height);
}

@implementation GameWindowController {
    GameSurfaceView *_surface;
    NSSize _gameResolution;
    BOOL _tiled;
}

- (instancetype)initWithView:(GameSurfaceView *)view title:(NSString *)title {
    /* 1280x720 points, smaller on a small screen. */
    NSRect visible = NSScreen.mainScreen.visibleFrame;
    CGFloat width = MIN(1280.0, floor(visible.size.width * 0.85));
    width = MIN(width, floor(visible.size.height * 0.85 * 16.0 / 9.0));
    NSRect content = NSMakeRect(0, 0, width, round(width * 9.0 / 16.0));

    NSWindow *window = [[NSWindow alloc]
        initWithContentRect:content
                  styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                            NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable
                    backing:NSBackingStoreBuffered
                      defer:NO];
    if (!(self = [super initWithWindow:window])) return nil;
    _surface = view;
    window.title = title;
    window.releasedWhenClosed = NO;
    window.backgroundColor = NSColor.blackColor;
    window.collectionBehavior = NSWindowCollectionBehaviorFullScreenPrimary;
    window.contentMinSize = NSMakeSize(480, 270);
    window.contentAspectRatio = content.size;
    window.contentView = view;
    window.delegate = self;
    [window center];
    /* Restores the frame from the last run, if there was one. Under
     * RecompLauncher nothing is kept outside its data folder. */
    if (!mac_recomplauncher_active()) [window setFrameAutosaveName:kFrameAutosaveName];
    [window makeFirstResponder:view];
    return self;
}

- (instancetype)initWithView:(GameSurfaceView *)view title:(NSString *)title
                   tileFrame:(NSRect)frame {
    NSWindow *window = [[GameTileWindow alloc] initWithContentRect:frame
                                                         styleMask:NSWindowStyleMaskBorderless
                                                           backing:NSBackingStoreBuffered
                                                             defer:NO];
    if (!(self = [super initWithWindow:window])) return nil;
    _surface = view;
    _tiled = YES;
    window.title = title;    /* shown in the Window menu and Mission Control */
    window.releasedWhenClosed = NO;
    window.backgroundColor = NSColor.blackColor;
    window.collectionBehavior = NSWindowCollectionBehaviorFullScreenNone;
    window.contentView = view;
    window.delegate = self;
    [window setFrame:frame display:NO];
    [window makeFirstResponder:view];
    return self;
}

- (BOOL)isFullScreen {
    return (self.window.styleMask & NSWindowStyleMaskFullScreen) != 0;
}

- (void)showWindowInFullScreen:(BOOL)fullScreen {
    [self showWindow:nil];
    [self.window makeKeyAndOrderFront:nil];
    if (fullScreen && !_tiled && !self.isFullScreen) [self.window toggleFullScreen:nil];
}

- (void)setGameResolution:(NSSize)pixels {
    if (pixels.width <= 0 || pixels.height <= 0 || NSEqualSizes(pixels, _gameResolution)) return;
    _gameResolution = pixels;
    _surface.contentAspect = pixels;
    /* A tile keeps its place; the surface adds bars instead. */
    if (!self.isFullScreen && !_tiled) [self fitWindowToGame];
}

/* Windowed: the content keeps the game's aspect ratio. The width stays, the
 * height follows, the top-left corner stays put, and the whole window stays
 * on the screen. */
- (void)fitWindowToGame {
    if (_gameResolution.width <= 0) return;
    NSWindow *window = self.window;
    window.contentAspectRatio = _gameResolution;

    CGFloat aspect = _gameResolution.width / _gameResolution.height;
    NSRect content = [window contentRectForFrameRect:window.frame];
    NSRect visible = (window.screen ?: NSScreen.mainScreen).visibleFrame;
    NSRect chrome = [window frameRectForContentRect:NSZeroRect];
    CGFloat maxHeight = visible.size.height - chrome.size.height;
    CGFloat maxWidth = visible.size.width - chrome.size.width;

    NSSize size = NSMakeSize(content.size.width, round(content.size.width / aspect));
    if (size.height > maxHeight) size = NSMakeSize(round(maxHeight * aspect), maxHeight);
    if (size.width > maxWidth) size = NSMakeSize(maxWidth, round(maxWidth / aspect));

    NSRect fitted = NSMakeRect(content.origin.x, NSMaxY(content) - size.height,
                               size.width, size.height);
    NSRect frame = [window constrainFrameRect:[window frameRectForContentRect:fitted]
                                     toScreen:window.screen];
    [window setFrame:frame display:YES animate:NO];
}

- (void)windowWillEnterFullScreen:(NSNotification *)note {
    /* Full screen fills the screen; the surface adds the bars. */
    self.window.resizeIncrements = NSMakeSize(1, 1);
}

- (void)windowDidEnterFullScreen:(NSNotification *)note {
    if (!mac_recomplauncher_active()) [NSUserDefaults.standardUserDefaults setBool:YES forKey:kFullScreenKey];
    [NSCursor setHiddenUntilMouseMoves:YES];
}

- (void)windowDidExitFullScreen:(NSNotification *)note {
    if (!mac_recomplauncher_active()) [NSUserDefaults.standardUserDefaults setBool:NO forKey:kFullScreenKey];
    [self fitWindowToGame];
}

@end

/* --- display modes ------------------------------------------------------ */
static const uint16_t kCommonModes[][2] = {
    { 640, 480 }, { 800, 600 }, { 1024, 768 }, { 1152, 864 },
    { 1280, 720 }, { 1280, 800 }, { 1280, 960 }, { 1280, 1024 },
    { 1366, 768 }, { 1440, 900 }, { 1600, 900 }, { 1600, 1200 },
    { 1680, 1050 }, { 1920, 1080 }, { 1920, 1200 }, { 2048, 1152 },
    { 2560, 1440 }, { 2560, 1600 }, { 2880, 1800 }, { 3200, 1800 },
    { 3840, 2160 }, { 5120, 2880 },
};

static uint32_t add_mode(uint32_t *sizes, uint32_t count, uint32_t capacity,
                         uint32_t width, uint32_t height, NSSize desktop) {
    if (count >= capacity || width > desktop.width || height > desktop.height) return count;
    for (uint32_t i = 0; i < count; i++)
        if (sizes[2 * i] == width && sizes[2 * i + 1] == height) return count;
    sizes[2 * count] = width;
    sizes[2 * count + 1] = height;
    return count + 1;
}

uint32_t GameDisplayModes(NSSize points, CGFloat scale, uint32_t *sizes,
                          uint32_t capacity, NSSize *desktop) {
    NSSize pixels = NSMakeSize(round(points.width * scale), round(points.height * scale));
    if (desktop) *desktop = pixels;

    /* The screen's own sizes first, so that they survive a full list. */
    uint32_t count = 0;
    count = add_mode(sizes, count, capacity, (uint32_t)pixels.width, (uint32_t)pixels.height, pixels);
    count = add_mode(sizes, count, capacity, (uint32_t)round(points.width),
                     (uint32_t)round(points.height), pixels);
    for (size_t i = 0; i < sizeof kCommonModes / sizeof kCommonModes[0]; i++)
        count = add_mode(sizes, count, capacity, kCommonModes[i][0], kCommonModes[i][1], pixels);
    return count;
}

/*
 * macOS game window: the Metal surface Direct3D presents to, and the window
 * around it.
 *
 *   GameSurfaceView      CAMetalLayer at the screen's pixel density, fitted to
 *                        the game's aspect ratio with black bars around it;
 *                        owns the native window record DXVK reads; hides the
 *                        mouse pointer while it is over the picture of the
 *                        focused window.
 *   GameWindowController resizable window that keeps the game's aspect ratio,
 *                        native macOS full screen (green button, View menu,
 *                        Control-Command-F), remembered frame and mode; or a
 *                        borderless tile of the screen (several copies side
 *                        by side, --tile).
 *   GameTileFrame        where tile i of n goes on a screen.
 *   GameDisplayModes     the resolutions offered to the game for a screen.
 *
 * No game code, no assets and no license data live in this file.
 */
#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#include <stdint.h>

NS_ASSUME_NONNULL_BEGIN

/* Window record handed to the image through port_set_native_window; same
 * layout as DxvkMacosWindow in DXVK's include/native/wsi/native_macos.h
 * (patches/dxvk-macos-moltenvk.patch). DXVK reads width/height on every
 * Present as the size to present into, in pixels. */
typedef struct MacNativeWindow {
    void *metal_layer;      /* CAMetalLayer* */
    int32_t width;
    int32_t height;
    int32_t format;
} MacNativeWindow;

@interface GameSurfaceView : NSView
@property(nonatomic, readonly) CAMetalLayer *metalLayer;
/* Size the game renders at; the surface keeps its aspect ratio. Zero fills
 * the view. */
@property(nonatomic) NSSize contentAspect;
/* The record for port_set_native_window; lives as long as the view. */
@property(nonatomic, readonly) MacNativeWindow *nativeWindow;
@end

@interface GameWindowController : NSWindowController <NSWindowDelegate>
- (instancetype)initWithView:(GameSurfaceView *)view title:(NSString *)title;
/* A borderless window covering `frame` (screen coordinates), fixed in place,
 * never full screen; it remembers nothing, so copies don't overwrite each
 * other's saved window. */
- (instancetype)initWithView:(GameSurfaceView *)view title:(NSString *)title
                   tileFrame:(NSRect)frame;
/* Shows the window, in full screen if `fullScreen`. */
- (void)showWindowInFullScreen:(BOOL)fullScreen;
/* The back buffer size the game chose (main thread). */
- (void)setGameResolution:(NSSize)pixels;
@property(nonatomic, readonly, getter=isFullScreen) BOOL fullScreen;
@end

/* Full screen or not when the window was last closed; NO the first time. */
BOOL GameWindowPrefersFullScreen(void);

/* Most copies one screen is split into. */
#define GAME_TILE_MAX 8

/* Tile `index` (1-based) of `count` (1..GAME_TILE_MAX) on `screen`: the whole
 * screen below the camera housing for 1, top and bottom halves for 2 (wide
 * halves fit a 16:9 picture better than tall ones), otherwise two rows of
 * ceil(count / 2) columns: 2x2 for 3-4, 3x2 for 5-6, 4x2 for 7-8 (left to
 * right, top row first). NSZeroRect when out of range. */
NSRect GameTileFrame(NSScreen *screen, unsigned index, unsigned count);

/* Resolutions for an area of `points` at `scale` pixels per point (a
 * screen, or one tile of it), as width/height pairs in `sizes` (capacity
 * `capacity` pairs): the area's size in pixels and in points, then common
 * sizes that fit. Returns the pair count; `desktop` gets the pixel size. */
uint32_t GameDisplayModes(NSSize points, CGFloat scale, uint32_t *sizes,
                          uint32_t capacity, NSSize *desktop);

NS_ASSUME_NONNULL_END

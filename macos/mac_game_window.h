/*
 * macOS game window: the Metal surface Direct3D presents to, and the window
 * around it.
 *
 *   GameSurfaceView      CAMetalLayer at the screen's pixel density, fitted to
 *                        the game's aspect ratio with black bars around it;
 *                        owns the native window record DXVK reads.
 *   GameWindowController resizable window that keeps the game's aspect ratio,
 *                        native macOS full screen (green button, View menu,
 *                        Control-Command-F), remembered frame and mode.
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
/* Shows the window, in full screen if `fullScreen`. */
- (void)showWindowInFullScreen:(BOOL)fullScreen;
/* The back buffer size the game chose (main thread). */
- (void)setGameResolution:(NSSize)pixels;
@property(nonatomic, readonly, getter=isFullScreen) BOOL fullScreen;
@end

/* Full screen or not when the window was last closed; NO the first time. */
BOOL GameWindowPrefersFullScreen(void);

/* Resolutions for `screen`, as width/height pairs in `sizes` (capacity
 * `capacity` pairs): common sizes that fit, the screen's size in points and its
 * size in pixels. Returns the pair count; `desktop` gets the pixel size. */
uint32_t GameDisplayModes(NSScreen *screen, uint32_t *sizes, uint32_t capacity,
                          NSSize *desktop);

NS_ASSUME_NONNULL_END

/*
 * The launcher window shown before the game starts: four tabs over
 * LauncherSettings.
 *
 *   Game      the game inside the app (a drop box moves it there), online
 *             server, intro, window, controller, whether the launcher shows
 *             at start
 *   Split Screen  the group for Play Split Screen: 2 to 8 copies, the extra
 *                 players' online names (kept for next time), new logins
 *   Graphics      for one game, or for the split-screen copies; each player
 *                 count keeps its own (eight copies need far less than one)
 *   Tweaks        changes to the game's behaviour: never muffle the music,
 *                 traffic amount as a percentage of the game's
 *
 * Every change is stored at once. Play starts one game, Play Split Screen
 * the group; each checks the settings first.
 *
 * No game code, no assets and no license data live in this file.
 */
#import <Cocoa/Cocoa.h>
#import "mac_launcher_settings.h"

NS_ASSUME_NONNULL_BEGIN

typedef NS_ENUM(NSInteger, LauncherChoice) {
    LauncherChoiceQuit,
    LauncherChoicePlay,             /* one game in this process */
    LauncherChoicePlaySplitScreen,  /* splitPlayerCount copies */
};

@interface LauncherWindowController : NSWindowController <NSWindowDelegate, NSTextFieldDelegate>
- (instancetype)initWithSettings:(LauncherSettings *)settings NS_DESIGNATED_INITIALIZER;
- (instancetype)initWithWindow:(nullable NSWindow *)window NS_UNAVAILABLE;
- (nullable instancetype)initWithCoder:(NSCoder *)coder NS_UNAVAILABLE;
- (instancetype)init NS_UNAVAILABLE;

/* Shows the window until a Play button, Quit or close. */
- (LauncherChoice)runModal;
/* "Ask for new logins" was ticked: one-off, not stored. */
@property(nonatomic, readonly) BOOL newLogins;
@end

NS_ASSUME_NONNULL_END

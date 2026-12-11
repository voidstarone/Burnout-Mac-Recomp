/*
 * Starting the game the way the launcher's settings say.
 *
 *   LauncherFillSize        pixels a copy fills: the main screen, or its tile.
 *   LauncherWriteGraphics   the graphics settings for a player count, into
 *                           every copy's config.ini.
 *   SplitScreenLaunch       runs macos/splitscreen.sh (in the app bundle:
 *                           Contents/Resources/splitscreen.sh) for 2 to 8
 *                           copies; the script starts the copies, the local
 *                           server and the companion logins.
 *
 * A single game needs no helper here: mac_host.m starts it in this process.
 *
 * No game code, no assets and no license data live in this file.
 */
#import <Cocoa/Cocoa.h>
#import "mac_launcher_settings.h"

NS_ASSUME_NONNULL_BEGIN

NSSize LauncherFillSize(NSUInteger player, NSUInteger players);

/* `players`: 1 for one game, else the split-screen copies. */
BOOL LauncherWriteGraphics(LauncherSettings *settings, NSUInteger players, NSError **error);

@interface SplitScreenLaunch : NSObject
- (instancetype)initWithSettings:(LauncherSettings *)settings
                      gameFolder:(NSString *)gameFolder
                      executable:(NSString *)executable NS_DESIGNATED_INITIALIZER;
- (instancetype)init NS_UNAVAILABLE;
/* Every extra player asks for its companion login again (--new-logins). */
@property(nonatomic) BOOL newLogins;
/* Starts the script in the background; its output goes to
 * <player 1's folder>/splitscreen.log. */
- (BOOL)start:(NSError **)error;
@property(nonatomic, readonly) NSString *logPath;
@end

NS_ASSUME_NONNULL_END

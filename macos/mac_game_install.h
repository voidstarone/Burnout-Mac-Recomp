/*
 * The game files inside the app: <app>/Contents/Resources/game (a bare
 * executable: game/ beside it). macos/package-app.sh puts them there; the
 * launcher moves a folder the player drops there.
 *
 * No game code, no assets and no license data live in this file.
 */
#import <Foundation/Foundation.h>

NS_ASSUME_NONNULL_BEGIN

@interface GameInstall : NSObject
/* Where the game belongs. */
+ (NSString *)destination;
/* The destination when it holds the game, else nil. */
+ (nullable NSString *)installedFolder;
/* The folder PORT_GAME_FOLDER names when it holds the game (RecompLauncher
 * passes the player's folder this way, so it is used where it is), else
 * +installedFolder. */
+ (nullable NSString *)gameFolder;
/* YES when +gameFolder comes from PORT_GAME_FOLDER. */
+ (BOOL)gameFolderFromEnvironment;
/* The folder in `folder`, or up to three levels below it, that holds the
 * game's executable (so the install folder or one above it both work);
 * nil if none does. */
+ (nullable NSURL *)gameFolderIn:(NSURL *)folder;
/* Moves `folder` (see +gameFolderIn:) to the destination on a background
 * queue: a rename on the same disk, a copy and delete across disks. Calls
 * `done` on the main queue with nil or the error. */
+ (void)moveGameFrom:(NSURL *)folder done:(void (^)(NSError *_Nullable error))done;
@end

NS_ASSUME_NONNULL_END

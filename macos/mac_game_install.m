/*
 * The game files inside the app (see mac_game_install.h). ARC.
 */
#import "mac_game_install.h"
#import "mac_launcher_settings.h"

static NSError *install_error(NSString *message) {
    return [NSError errorWithDomain:@"BurnoutLauncher" code:2 userInfo:@{NSLocalizedDescriptionKey: message}];
}

@implementation GameInstall

+ (NSString *)destination {
    return [NSBundle.mainBundle.resourcePath stringByAppendingPathComponent:@"game"];
}

+ (NSString *)installedFolder {
    NSString *folder = [self destination];
    return LauncherIsGameFolder(folder) ? folder : nil;
}

static NSString *environment_folder(void) {
    const char *path = getenv("PORT_GAME_FOLDER");
    if (!path || !*path) return nil;
    NSString *folder = [NSFileManager.defaultManager stringWithFileSystemRepresentation:path length:strlen(path)];
    return LauncherIsGameFolder(folder) ? folder : nil;
}

+ (NSString *)gameFolder {
    return environment_folder() ?: [self installedFolder];
}

+ (BOOL)gameFolderFromEnvironment {
    return environment_folder() != nil;
}

+ (NSURL *)gameFolderIn:(NSURL *)folder {
    if (LauncherIsGameFolder(folder.path)) return folder;
    NSDirectoryEnumerator<NSURL *> *walk =
        [NSFileManager.defaultManager enumeratorAtURL:folder
                           includingPropertiesForKeys:@[ NSURLIsDirectoryKey ]
                                              options:NSDirectoryEnumerationSkipsHiddenFiles |
                                                      NSDirectoryEnumerationSkipsPackageDescendants
                                         errorHandler:nil];
    for (NSURL *item in walk) {
        if (walk.level >= 3) [walk skipDescendants];
        NSNumber *directory = nil;
        [item getResourceValue:&directory forKey:NSURLIsDirectoryKey error:NULL];
        /* Wine's DirectX redistributable folder also has executables in it. */
        if (directory.boolValue && LauncherIsGameFolder(item.path) &&
            ![item.lastPathComponent isEqualToString:@"DirectX"])
            return item;
    }
    return nil;
}

+ (void)moveGameFrom:(NSURL *)dropped done:(void (^)(NSError *))done {
    NSURL *source = [self gameFolderIn:dropped];
    NSURL *target = [NSURL fileURLWithPath:[self destination]];
    void (^finish)(NSError *) = ^(NSError *error) { dispatch_async(dispatch_get_main_queue(), ^{ done(error); }); };
    if (!source) {
        finish(install_error(@"That folder has no BurnoutParadise.exe in it. Drop the game's install folder."));
        return;
    }
    if ([target.path hasPrefix:source.path]) {
        finish(install_error(@"That folder holds this app; drop the game's own folder."));
        return;
    }
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSFileManager *files = NSFileManager.defaultManager;
        NSError *error = nil;
        /* A leftover without the game (an interrupted move) is in the way. */
        if ([files fileExistsAtPath:target.path] && !LauncherIsGameFolder(target.path) &&
            ![files removeItemAtURL:target error:&error]) {
            finish(error);
            return;
        }
        if ([files fileExistsAtPath:target.path]) {
            finish(install_error(@"The app already holds the game."));
            return;
        }
        [files moveItemAtURL:source toURL:target error:&error];
        finish(error);
    });
}

@end

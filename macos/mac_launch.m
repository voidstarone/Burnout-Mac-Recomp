/*
 * Starting the game the way the launcher's settings say (see mac_launch.h).
 * ARC.
 */
#import "mac_launch.h"
#import "mac_game_window.h"

static NSString *const kErrorDomain = @"BurnoutLauncher";

static NSError *launch_error(NSString *message) {
    return [NSError errorWithDomain:kErrorDomain code:1 userInfo:@{NSLocalizedDescriptionKey: message}];
}

NSSize LauncherFillSize(NSUInteger player, NSUInteger players) {
    NSScreen *screen = NSScreen.mainScreen;
    if (!screen) return NSZeroSize;
    NSSize points = players > 1 ? GameTileFrame(screen, (unsigned)player, (unsigned)players).size : screen.frame.size;
    CGFloat scale = screen.backingScaleFactor;
    return NSMakeSize(round(points.width * scale), round(points.height * scale));
}

BOOL LauncherWriteGraphics(LauncherSettings *settings, NSUInteger players, NSError **error) {
    GameGraphicsSettings *graphics = [settings graphicsForPlayerCount:players];
    for (NSUInteger player = 1; player <= players; player++) {
        GameConfigFile *file = [[GameConfigFile alloc] initWithUserRoot:LauncherUserFolder(player)];
        if (![file writeGraphics:graphics fillSize:LauncherFillSize(player, players) error:error]) return NO;
    }
    return YES;
}

@implementation SplitScreenLaunch {
    LauncherSettings *_settings;
    NSString *_gameFolder;
    NSString *_executable;
}

- (instancetype)initWithSettings:(LauncherSettings *)settings gameFolder:(NSString *)gameFolder
                      executable:(NSString *)executable {
    if ((self = [super init])) {
        _settings = settings;
        _gameFolder = [gameFolder copy];
        _executable = [executable copy];
        _logPath = [LauncherUserFolder(1) stringByAppendingPathComponent:@"splitscreen.log"];
    }
    return self;
}

/* The script in the app bundle, else the source tree's (out/macos/burnout-mac
 * runs from <repo>/out/macos). */
- (NSString *)scriptPath {
    NSString *bundled = [NSBundle.mainBundle pathForResource:@"splitscreen" ofType:@"sh"];
    if (bundled) return bundled;
    NSString *tree = [[[_executable stringByDeletingLastPathComponent] stringByAppendingPathComponent:@"../../macos/splitscreen.sh"]
        stringByStandardizingPath];
    return [NSFileManager.defaultManager isReadableFileAtPath:tree] ? tree : nil;
}

/* Players 2..n's names for --names; empty entries keep the server's choice. */
- (NSString *)names {
    NSMutableArray<NSString *> *names = [NSMutableArray array];
    for (NSUInteger player = 2; player <= _settings.splitPlayerCount; player++)
        [names addObject:[_settings nameForPlayer:player]];
    return [names componentsJoinedByString:@","];
}

- (NSDictionary<NSString *, NSString *> *)environment {
    NSMutableDictionary *environment = [NSProcessInfo.processInfo.environment mutableCopy];
    environment[@"BURNOUT_MAC"] = _executable;
    /* A self-contained app carries the server next to the game; its accounts
     * then live with the user data, not in the read-only bundle. */
    NSString *server = [[_executable stringByDeletingLastPathComponent] stringByAppendingPathComponent:@"paradise-server"];
    if ([NSBundle.mainBundle pathForResource:@"splitscreen" ofType:@"sh"] &&
        [NSFileManager.defaultManager isExecutableFileAtPath:server]) {
        environment[@"SPLITSCREEN_SERVER_EXE"] = server;
        environment[@"SPLITSCREEN_ACCOUNTS"] = [LauncherUserFolder(1) stringByAppendingPathComponent:@"server/accounts.txt"];
    }
    return environment;
}

- (BOOL)start:(NSError **)error {
    NSString *script = [self scriptPath];
    if (!script) {
        if (error) *error = launch_error(@"splitscreen.sh was not found next to the app.");
        return NO;
    }
    NSString *server = _settings.serverArgument;
    if ([server isEqualToString:@"off"]) {
        if (error) *error = launch_error(@"Split screen plays through an online server: pick one in the Game tab.");
        return NO;
    }
    NSMutableArray<NSString *> *arguments = [NSMutableArray arrayWithObjects:script, @"--server", server, nil];
    if (self.newLogins) [arguments addObject:@"--new-logins"];
    NSString *names = [self names];
    if ([names stringByReplacingOccurrencesOfString:@"," withString:@""].length)
        [arguments addObjectsFromArray:@[ @"--names", names ]];
    [arguments addObjectsFromArray:@[ @(_settings.splitPlayerCount).stringValue, @"--game", _gameFolder ]];
    if (_settings.skipIntro) [arguments addObject:@"--skip-intro"];
    if (_settings.clearMusic) [arguments addObject:@"--clear-music"];
    if (_settings.noPaintShops) [arguments addObject:@"--no-paint-shops"];
    if (_settings.keepSpeedDriveThroughs) [arguments addObject:@"--keep-speed-drive-throughs"];
    if (_settings.noDriveThroughSlowmo) [arguments addObject:@"--no-drive-through-slowmo"];
    if (_settings.trafficPercent != LAUNCHER_DEFAULT_TRAFFIC_PERCENT)
        [arguments addObjectsFromArray:@[ @"--traffic", @(_settings.trafficPercent).stringValue ]];
    if (_settings.trafficNearby) [arguments addObject:@"--traffic-nearby"];
    if (_settings.trafficClose) [arguments addObject:@"--traffic-close"];

    [NSFileManager.defaultManager createDirectoryAtPath:LauncherUserFolder(1) withIntermediateDirectories:YES
                                             attributes:nil error:NULL];
    if (![NSFileManager.defaultManager createFileAtPath:self.logPath contents:nil attributes:nil]) {
        if (error) *error = launch_error([NSString stringWithFormat:@"Cannot write %@.", self.logPath]);
        return NO;
    }
    NSFileHandle *log = [NSFileHandle fileHandleForWritingAtPath:self.logPath];

    NSTask *task = [[NSTask alloc] init];
    task.executableURL = [NSURL fileURLWithPath:@"/bin/sh"];
    task.arguments = arguments;
    task.environment = [self environment];
    task.currentDirectoryURL = [NSURL fileURLWithPath:script.stringByDeletingLastPathComponent];
    task.standardInput = NSFileHandle.fileHandleWithNullDevice;
    task.standardOutput = log;
    task.standardError = log;
    return [task launchAndReturnError:error];
}

@end

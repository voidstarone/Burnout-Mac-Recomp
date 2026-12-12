/*
 * The launcher's settings, kept in the app's user defaults: online server,
 * start options, the split-screen group (how many and their names, kept for
 * the next time), and one set of graphics settings per player count (one
 * copy can afford more than each of eight).
 *
 * No game code, no assets and no license data live in this file.
 */
#import <Foundation/Foundation.h>
#import "mac_game_config.h"

NS_ASSUME_NONNULL_BEGIN

/* Most players on one Mac (GAME_TILE_MAX, server CompanionSlot::LAST). */
#define LAUNCHER_MAX_PLAYERS 8

/* Traffic as a percentage of the game's (--traffic; PORT_TRAFFIC_MAX_PERCENT
 * in runtime/port_traffic.h). 100 leaves the game's traffic alone. */
#define LAUNCHER_DEFAULT_TRAFFIC_PERCENT 100
#define LAUNCHER_MAX_TRAFFIC_PERCENT 1000

/* The project's public online server. */
extern NSString *const LauncherPublicServer;

typedef NS_ENUM(NSInteger, LauncherServer) {
    LauncherServerPublic = 0,    /* LauncherPublicServer */
    LauncherServerLocal = 1,     /* a server on this Mac, started for split screen */
    LauncherServerCustom = 2,    /* customServer */
    LauncherServerOff = 3,       /* offline */
};

typedef NS_ENUM(NSInteger, LauncherWindowMode) {
    LauncherWindowModeLastUsed = 0,
    LauncherWindowModeWindow = 1,
    LauncherWindowModeFullScreen = 2,
};

/* User folder of player `player` (1-based): the usual one for player 1,
 * BurnoutPR-p<n> beside it for the others (macos/splitscreen.sh). */
NSString *LauncherUserFolder(NSUInteger player);

/* A folder with the game's executable in it. */
BOOL LauncherIsGameFolder(NSString *_Nullable folder);

/* An online name the server accepts (3 to 16 letters, digits, '_' or '-',
 * starting with a letter), or empty. */
BOOL LauncherIsValidPlayerName(NSString *name);

@interface LauncherSettings : NSObject
- (instancetype)initWithDefaults:(NSUserDefaults *)defaults NS_DESIGNATED_INITIALIZER;
- (instancetype)init NS_UNAVAILABLE;

/* Every setter stores at once. */
@property(nonatomic) LauncherServer server;
@property(nonatomic, copy) NSString *customServer;
@property(nonatomic) BOOL skipIntro;
/* Never muffle the music (--clear-music). */
@property(nonatomic) BOOL clearMusic;
/* Paint shops leave the car's colour as it is (--no-paint-shops). */
@property(nonatomic) BOOL noPaintShops;
/* Drive-throughs leave the car's speed and line as they are (--keep-speed-drive-throughs). */
@property(nonatomic) BOOL keepSpeedDriveThroughs;
/* Drive-throughs play no slow motion or camera cut (--no-drive-through-slowmo). */
@property(nonatomic) BOOL noDriveThroughSlowmo;
/* Traffic: 0..LAUNCHER_MAX_TRAFFIC_PERCENT percent of the game's. */
@property(nonatomic) NSInteger trafficPercent;
/* Spend the traffic pool on the roads near the player (--traffic-nearby). */
@property(nonatomic) BOOL trafficNearby;
/* Add traffic near the player, behind the camera (--traffic-close). */
@property(nonatomic) BOOL trafficClose;
@property(nonatomic) LauncherWindowMode windowMode;
/* Controller for single-player games: 1..8, 0 = none. */
@property(nonatomic) NSUInteger padSlot;
/* Copies for "Play Split Screen": 2..LAUNCHER_MAX_PLAYERS. */
@property(nonatomic) NSUInteger splitPlayerCount;
/* What was played last: started again when the launcher stays hidden. */
@property(nonatomic) BOOL lastPlayedSplitScreen;
/* Show the launcher when the app starts without options (holding Option
 * shows it anyway). */
@property(nonatomic) BOOL showAtStart;

/* Online name for player 2..LAUNCHER_MAX_PLAYERS; empty = the server's
 * choice (<player 1's name>-<n>). */
- (NSString *)nameForPlayer:(NSUInteger)player;
- (void)setName:(NSString *)name forPlayer:(NSUInteger)player;

- (GameGraphicsSettings *)graphicsForPlayerCount:(NSUInteger)players;
- (void)setGraphics:(GameGraphicsSettings *)graphics forPlayerCount:(NSUInteger)players;

/* The host for --online-server / PORT_ONLINE_SERVER: a host name, "local"
 * (split screen only), or "off". */
- (NSString *)serverArgument;
@end

NS_ASSUME_NONNULL_END

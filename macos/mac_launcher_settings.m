/*
 * The launcher's settings in user defaults (see mac_launcher_settings.h).
 * ARC.
 */
#import "mac_launcher_settings.h"
#include "mac_recomplauncher.h"
#include <string.h>

NSString *const LauncherPublicServer = @"burnout.ratbum.com";

static NSString *const kServerKey = @"LauncherServer";
static NSString *const kCustomServerKey = @"LauncherCustomServer";
static NSString *const kSkipIntroKey = @"LauncherSkipIntro";
static NSString *const kClearMusicKey = @"LauncherClearMusic";
static NSString *const kNoPaintShopsKey = @"LauncherNoPaintShops";
static NSString *const kKeepSpeedDriveThroughsKey = @"LauncherKeepSpeedDriveThroughs";
static NSString *const kNoDriveThroughSlowmoKey = @"LauncherNoDriveThroughSlowmo";
static NSString *const kTrafficPercentKey = @"LauncherTrafficPercent";
static NSString *const kTrafficNearbyKey = @"LauncherTrafficNearby";
static NSString *const kTrafficCloseKey = @"LauncherTrafficClose";
static NSString *const kWindowModeKey = @"LauncherWindowMode";
static NSString *const kPadSlotKey = @"LauncherPad";
static NSString *const kSplitPlayersKey = @"LauncherSplitPlayers";
static NSString *const kLastPlayedSplitKey = @"LauncherLastPlayedSplit";
static NSString *const kShowAtStartKey = @"LauncherShowAtStart";
static NSString *const kNamesKey = @"LauncherPlayerNames";
static NSString *const kGraphicsKey = @"LauncherGraphics";   /* { "<count>": settings } */

NSString *LauncherUserFolder(NSUInteger player) {
    /* Under RecompLauncher the first player's folder is its data folder, as
     * in mac_host.m, so these settings reach the game. */
    const char *data = mac_recomplauncher_data();
    if (player <= 1 && data) return [NSFileManager.defaultManager stringWithFileSystemRepresentation:data length:strlen(data)];
    NSString *support = [NSSearchPathForDirectoriesInDomains(NSApplicationSupportDirectory, NSUserDomainMask, YES) firstObject];
    NSString *name = player <= 1 ? @"BurnoutPR" : [NSString stringWithFormat:@"BurnoutPR-p%lu", (unsigned long)player];
    return [support stringByAppendingPathComponent:name];
}

BOOL LauncherIsGameFolder(NSString *folder) {
    if (!folder.length) return NO;
    NSFileManager *files = NSFileManager.defaultManager;
    return [files fileExistsAtPath:[folder stringByAppendingPathComponent:@"BurnoutParadise.exe"]] ||
           [files fileExistsAtPath:[folder stringByAppendingPathComponent:@"BurnoutPR.exe"]];
}

BOOL LauncherIsValidPlayerName(NSString *name) {
    if (name.length == 0) return YES;
    NSPredicate *rule = [NSPredicate predicateWithFormat:@"SELF MATCHES %@", @"[A-Za-z][A-Za-z0-9_-]{2,15}"];
    return [rule evaluateWithObject:name];
}

@implementation LauncherSettings {
    NSUserDefaults *_defaults;
}

- (instancetype)initWithDefaults:(NSUserDefaults *)defaults {
    if ((self = [super init])) {
        _defaults = defaults;
        [_defaults registerDefaults:@{
            kServerKey: @(LauncherServerPublic), kCustomServerKey: @"", kSkipIntroKey: @NO, kClearMusicKey: @NO,
            kNoPaintShopsKey: @NO, kKeepSpeedDriveThroughsKey: @NO, kNoDriveThroughSlowmoKey: @NO,
            kTrafficPercentKey: @(LAUNCHER_DEFAULT_TRAFFIC_PERCENT), kTrafficNearbyKey: @NO, kTrafficCloseKey: @NO,
            kWindowModeKey: @(LauncherWindowModeLastUsed), kPadSlotKey: @1, kSplitPlayersKey: @2, kLastPlayedSplitKey: @NO,
            kShowAtStartKey: @YES,
        }];
    }
    return self;
}

- (LauncherServer)server {
    NSInteger value = [_defaults integerForKey:kServerKey];
    return value >= LauncherServerPublic && value <= LauncherServerOff ? (LauncherServer)value : LauncherServerPublic;
}
- (void)setServer:(LauncherServer)server { [_defaults setInteger:server forKey:kServerKey]; }

- (NSString *)customServer { return [_defaults stringForKey:kCustomServerKey] ?: @""; }
- (void)setCustomServer:(NSString *)host {
    NSString *trimmed = [host stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    [_defaults setObject:trimmed forKey:kCustomServerKey];
}

- (BOOL)skipIntro { return [_defaults boolForKey:kSkipIntroKey]; }
- (void)setSkipIntro:(BOOL)skip { [_defaults setBool:skip forKey:kSkipIntroKey]; }

- (BOOL)clearMusic { return [_defaults boolForKey:kClearMusicKey]; }
- (void)setClearMusic:(BOOL)clear { [_defaults setBool:clear forKey:kClearMusicKey]; }

- (BOOL)noPaintShops { return [_defaults boolForKey:kNoPaintShopsKey]; }
- (void)setNoPaintShops:(BOOL)off { [_defaults setBool:off forKey:kNoPaintShopsKey]; }

- (BOOL)keepSpeedDriveThroughs { return [_defaults boolForKey:kKeepSpeedDriveThroughsKey]; }
- (void)setKeepSpeedDriveThroughs:(BOOL)keep { [_defaults setBool:keep forKey:kKeepSpeedDriveThroughsKey]; }

- (BOOL)noDriveThroughSlowmo { return [_defaults boolForKey:kNoDriveThroughSlowmoKey]; }
- (void)setNoDriveThroughSlowmo:(BOOL)off { [_defaults setBool:off forKey:kNoDriveThroughSlowmoKey]; }

- (NSInteger)trafficPercent {
    NSInteger value = [_defaults integerForKey:kTrafficPercentKey];
    return MIN(MAX(value, 0), LAUNCHER_MAX_TRAFFIC_PERCENT);
}
- (void)setTrafficPercent:(NSInteger)percent {
    [_defaults setInteger:MIN(MAX(percent, 0), LAUNCHER_MAX_TRAFFIC_PERCENT) forKey:kTrafficPercentKey];
}

- (BOOL)trafficNearby { return [_defaults boolForKey:kTrafficNearbyKey]; }
- (void)setTrafficNearby:(BOOL)nearby { [_defaults setBool:nearby forKey:kTrafficNearbyKey]; }

- (BOOL)trafficClose { return [_defaults boolForKey:kTrafficCloseKey]; }
- (void)setTrafficClose:(BOOL)close { [_defaults setBool:close forKey:kTrafficCloseKey]; }

- (LauncherWindowMode)windowMode {
    NSInteger value = [_defaults integerForKey:kWindowModeKey];
    return value >= LauncherWindowModeLastUsed && value <= LauncherWindowModeFullScreen ? (LauncherWindowMode)value
                                                                                       : LauncherWindowModeLastUsed;
}
- (void)setWindowMode:(LauncherWindowMode)mode { [_defaults setInteger:mode forKey:kWindowModeKey]; }

- (NSUInteger)padSlot { return (NSUInteger)MIN(MAX([_defaults integerForKey:kPadSlotKey], 0), LAUNCHER_MAX_PLAYERS); }
- (void)setPadSlot:(NSUInteger)slot { [_defaults setInteger:(NSInteger)MIN(slot, LAUNCHER_MAX_PLAYERS) forKey:kPadSlotKey]; }

- (NSUInteger)splitPlayerCount {
    return (NSUInteger)MIN(MAX([_defaults integerForKey:kSplitPlayersKey], 2), LAUNCHER_MAX_PLAYERS);
}
- (void)setSplitPlayerCount:(NSUInteger)count {
    [_defaults setInteger:(NSInteger)MIN(MAX(count, 2u), LAUNCHER_MAX_PLAYERS) forKey:kSplitPlayersKey];
}

- (BOOL)lastPlayedSplitScreen { return [_defaults boolForKey:kLastPlayedSplitKey]; }
- (void)setLastPlayedSplitScreen:(BOOL)split { [_defaults setBool:split forKey:kLastPlayedSplitKey]; }

- (BOOL)showAtStart { return [_defaults boolForKey:kShowAtStartKey]; }
- (void)setShowAtStart:(BOOL)show { [_defaults setBool:show forKey:kShowAtStartKey]; }

- (NSString *)nameForPlayer:(NSUInteger)player {
    NSDictionary *names = [_defaults dictionaryForKey:kNamesKey];
    NSString *name = names[@(player).stringValue];
    return [name isKindOfClass:NSString.class] ? name : @"";
}

- (void)setName:(NSString *)name forPlayer:(NSUInteger)player {
    NSMutableDictionary *names = [[_defaults dictionaryForKey:kNamesKey] mutableCopy] ?: [NSMutableDictionary dictionary];
    NSString *trimmed = [name stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    names[@(player).stringValue] = trimmed;
    [_defaults setObject:names forKey:kNamesKey];
}

- (GameGraphicsSettings *)graphicsForPlayerCount:(NSUInteger)players {
    NSDictionary *saved = [_defaults dictionaryForKey:kGraphicsKey][@(players).stringValue];
    return (saved ? [GameGraphicsSettings settingsWithDictionary:saved] : nil)
        ?: [GameGraphicsSettings defaultsForPlayerCount:players];
}

- (void)setGraphics:(GameGraphicsSettings *)graphics forPlayerCount:(NSUInteger)players {
    NSMutableDictionary *all = [[_defaults dictionaryForKey:kGraphicsKey] mutableCopy] ?: [NSMutableDictionary dictionary];
    all[@(players).stringValue] = graphics.dictionaryRepresentation;
    [_defaults setObject:all forKey:kGraphicsKey];
}

- (NSString *)serverArgument {
    switch (self.server) {
        case LauncherServerPublic: return LauncherPublicServer;
        case LauncherServerLocal: return @"local";
        case LauncherServerCustom: return self.customServer.length ? self.customServer : LauncherPublicServer;
        case LauncherServerOff: return @"off";
    }
    return LauncherPublicServer;
}

@end

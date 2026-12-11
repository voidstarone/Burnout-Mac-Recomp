/*
 * The game's graphics settings and its config.ini.
 *
 *   GameGraphicsSettings  the values the launcher sets, with the ranges the
 *                         game's own reader (0x007CC680) clamps them to.
 *   GameConfigFile        <user folder>/AppData/Local/Criterion Games/
 *                         Burnout Paradise/config.ini: writes those values,
 *                         keeps every other line.
 *
 * The game reads config.ini once at start and writes it back when its
 * options change. Unless OverallQuality is Custom (3), the game replaces
 * Shadows, EnvironmentMap, MotionBlur, Textures and SSAO with the preset's
 * values (0x007CD0B0) when it reads them.
 *
 * No game code, no assets and no license data live in this file.
 */
#import <Foundation/Foundation.h>

NS_ASSUME_NONNULL_BEGIN

typedef NS_ENUM(NSInteger, GameQuality) {
    GameQualityLow = 0,
    GameQualityMedium = 1,
    GameQualityHigh = 2,
    GameQualityCustom = 3,
};

@interface GameGraphicsSettings : NSObject <NSCopying>
/* Back buffer size in pixels; 0 x 0 fills the screen, or the tile in split
 * screen. */
@property(nonatomic) NSInteger width;
@property(nonatomic) NSInteger height;
/* One of +aspectRatios ("Auto", "16x9", ...). */
@property(nonatomic, copy) NSString *aspectRatio;
/* Setting Low, Medium or High also sets the effects below to that preset's
 * values, as the game does when it reads the file; Custom keeps them. */
@property(nonatomic) GameQuality overallQuality;
/* 0 low, 1 medium, 2 high; chosen freely with GameQualityCustom only. */
@property(nonatomic) NSInteger shadows;
@property(nonatomic) NSInteger motionBlur;
@property(nonatomic) NSInteger textures;
@property(nonatomic) BOOL environmentMap;
@property(nonatomic) BOOL ambientOcclusion;   /* SSAO */
/* Samples per pixel, 0 = off; independent of the quality preset. */
@property(nonatomic) NSInteger antiAliasing;
/* 0 to 100; 50 is the game's default. */
@property(nonatomic) NSInteger brightness;
@property(nonatomic) NSInteger contrast;

/* What the launcher starts with for `players` copies on one Mac: lower for
 * more copies, since every copy renders a whole game. */
+ (instancetype)defaultsForPlayerCount:(NSUInteger)players;
/* nil when `dictionary` is not one -dictionaryRepresentation made. */
+ (nullable instancetype)settingsWithDictionary:(NSDictionary *)dictionary;
- (NSDictionary<NSString *, id> *)dictionaryRepresentation;

/* The AspectRatio values the game knows (0x00B266C0), "Auto" first. */
+ (NSArray<NSString *> *)aspectRatios;
@end

@interface GameConfigFile : NSObject
- (instancetype)initWithUserRoot:(NSString *)userRoot NS_DESIGNATED_INITIALIZER;
- (instancetype)init NS_UNAVAILABLE;
@property(nonatomic, readonly) NSString *path;
/* Writes `settings` into the file, creating it if needed. A 0 x 0 size is
 * written as `fill` (pixels). */
- (BOOL)writeGraphics:(GameGraphicsSettings *)settings fillSize:(NSSize)fill error:(NSError **)error;
@end

NS_ASSUME_NONNULL_END

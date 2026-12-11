/*
 * The game's graphics settings and its config.ini (see mac_game_config.h).
 * ARC.
 */
#import "mac_game_config.h"

/* Ranges from the game's config.ini reader (0x007CC680). */
static const NSInteger kLevelMax = 2;           /* Shadows, MotionBlur, Textures */
static const NSInteger kAntiAliasingMax = 16;
static const NSInteger kPercentMax = 100;       /* Brightness, Contrast */
static const NSInteger kDefaultPercent = 50;

static NSInteger clamp(NSInteger value, NSInteger low, NSInteger high) {
    return value < low ? low : value > high ? high : value;
}

@implementation GameGraphicsSettings

+ (NSArray<NSString *> *)aspectRatios {
    return @[ @"Auto", @"4x3", @"16x9", @"5x4", @"16x10", @"15x9", @"15x10" ];
}

/* The values the game's presets give (0x007CD0B0), so that switching to
 * Custom starts from the preset that was chosen. */
- (void)setOverallQuality:(GameQuality)quality {
    _overallQuality = quality;
    if (quality != GameQualityCustom) [self takeValuesOfPreset:quality];
}

- (void)takeValuesOfPreset:(GameQuality)quality {
    switch (quality) {
        case GameQualityLow:
            self.shadows = 0; self.motionBlur = 0; self.textures = 0; self.environmentMap = NO;
            break;
        case GameQualityMedium:
            self.shadows = 1; self.motionBlur = 1; self.textures = 0; self.environmentMap = YES;
            break;
        case GameQualityHigh:
        case GameQualityCustom:
            self.shadows = 2; self.motionBlur = 2; self.textures = 2; self.environmentMap = YES;
            break;
    }
    self.ambientOcclusion = NO;
}

+ (instancetype)defaultsForPlayerCount:(NSUInteger)players {
    GameGraphicsSettings *settings = [[self alloc] init];
    settings.aspectRatio = @"Auto";
    settings.overallQuality = players <= 1 ? GameQualityHigh : players == 2 ? GameQualityMedium : GameQualityLow;
    settings.brightness = kDefaultPercent;
    settings.contrast = kDefaultPercent;
    return settings;
}

+ (instancetype)settingsWithDictionary:(NSDictionary *)dictionary {
    if (![dictionary isKindOfClass:NSDictionary.class]) return nil;
    NSInteger (^number)(NSString *, NSInteger) = ^NSInteger(NSString *key, NSInteger fallback) {
        id value = dictionary[key];
        return [value isKindOfClass:NSNumber.class] ? [value integerValue] : fallback;
    };
    GameGraphicsSettings *settings = [[self alloc] init];
    settings.width = MAX(0, number(@"Width", 0));
    settings.height = MAX(0, number(@"Height", 0));
    if (!settings.width || !settings.height) settings.width = settings.height = 0;
    NSString *aspect = dictionary[@"AspectRatio"];
    settings.aspectRatio = [self.aspectRatios containsObject:aspect] ? aspect : @"Auto";
    settings.shadows = clamp(number(@"Shadows", 1), 0, kLevelMax);
    settings.motionBlur = clamp(number(@"MotionBlur", 1), 0, kLevelMax);
    settings.textures = clamp(number(@"Textures", 0), 0, kLevelMax);
    settings.environmentMap = number(@"EnvironmentMap", 1) != 0;
    settings.ambientOcclusion = number(@"SSAO", 0) != 0;
    /* After the effects: a preset replaces them. */
    settings.overallQuality = (GameQuality)clamp(number(@"OverallQuality", GameQualityMedium), GameQualityLow, GameQualityCustom);
    settings.antiAliasing = clamp(number(@"AntiAliasing", 0), 0, kAntiAliasingMax);
    settings.brightness = clamp(number(@"Brightness", kDefaultPercent), 0, kPercentMax);
    settings.contrast = clamp(number(@"Contrast", kDefaultPercent), 0, kPercentMax);
    return settings;
}

- (NSDictionary<NSString *, id> *)dictionaryRepresentation {
    return @{
        @"Width": @(self.width), @"Height": @(self.height), @"AspectRatio": self.aspectRatio,
        @"OverallQuality": @(self.overallQuality), @"Shadows": @(self.shadows),
        @"MotionBlur": @(self.motionBlur), @"Textures": @(self.textures),
        @"EnvironmentMap": @(self.environmentMap ? 1 : 0), @"SSAO": @(self.ambientOcclusion ? 1 : 0),
        @"AntiAliasing": @(self.antiAliasing), @"Brightness": @(self.brightness), @"Contrast": @(self.contrast),
    };
}

- (id)copyWithZone:(NSZone *)zone {
    return [GameGraphicsSettings settingsWithDictionary:self.dictionaryRepresentation];
}

@end

/* --- config.ini ------------------------------------------------------------ */

/* An INI file as lines, edited in place so that keys the launcher doesn't
 * know (telemetry, adapter, monitors) survive. */
@interface IniLines : NSObject
- (instancetype)initWithText:(NSString *)text;
- (void)setValue:(NSString *)value forKey:(NSString *)key inSection:(NSString *)section;
- (NSString *)text;
@end

@implementation IniLines {
    NSMutableArray<NSString *> *_lines;
    NSString *_newline;
}

- (instancetype)initWithText:(NSString *)text {
    if ((self = [super init])) {
        _newline = [text containsString:@"\r\n"] ? @"\r\n" : @"\n";
        text = [text stringByReplacingOccurrencesOfString:@"\r\n" withString:@"\n"];
        _lines = [[text componentsSeparatedByCharactersInSet:NSCharacterSet.newlineCharacterSet] mutableCopy];
        while (_lines.count && _lines.lastObject.length == 0) [_lines removeLastObject];
    }
    return self;
}

static NSString *section_name(NSString *line) {
    NSString *trimmed = [line stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
    if (trimmed.length < 2 || ![trimmed hasPrefix:@"["] || ![trimmed hasSuffix:@"]"]) return nil;
    return [trimmed substringWithRange:NSMakeRange(1, trimmed.length - 2)];
}

static NSString *key_name(NSString *line) {
    NSRange equals = [line rangeOfString:@"="];
    if (equals.location == NSNotFound) return nil;
    return [[line substringToIndex:equals.location]
        stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
}

- (void)setValue:(NSString *)value forKey:(NSString *)key inSection:(NSString *)section {
    NSString *entry = [NSString stringWithFormat:@"%@=%@", key, value];
    NSUInteger insertAt = NSNotFound;
    BOOL inSection = NO;
    for (NSUInteger i = 0; i < _lines.count; i++) {
        NSString *name = section_name(_lines[i]);
        if (name) {
            if (inSection) break;
            inSection = [name caseInsensitiveCompare:section] == NSOrderedSame;
            if (inSection) insertAt = i + 1;
            continue;
        }
        if (!inSection) continue;
        if ([key_name(_lines[i]) caseInsensitiveCompare:key] == NSOrderedSame) {
            _lines[i] = entry;
            return;
        }
        if (_lines[i].length) insertAt = i + 1;
    }
    if (insertAt == NSNotFound) {
        [_lines addObject:[NSString stringWithFormat:@"[%@]", section]];
        insertAt = _lines.count;
    }
    [_lines insertObject:entry atIndex:insertAt];
}

- (NSString *)text {
    return [[_lines componentsJoinedByString:_newline] stringByAppendingString:_newline];
}

@end

@implementation GameConfigFile

- (instancetype)initWithUserRoot:(NSString *)userRoot {
    if ((self = [super init])) {
        _path = [userRoot stringByAppendingPathComponent:@"AppData/Local/Criterion Games/Burnout Paradise/config.ini"];
    }
    return self;
}

- (BOOL)writeGraphics:(GameGraphicsSettings *)settings fillSize:(NSSize)fill error:(NSError **)error {
    NSString *text = [NSString stringWithContentsOfFile:self.path encoding:NSWindowsCP1252StringEncoding error:NULL] ?: @"";
    IniLines *ini = [[IniLines alloc] initWithText:text];
    NSInteger width = settings.width ?: (NSInteger)fill.width;
    NSInteger height = settings.height ?: (NSInteger)fill.height;
    NSString *(^number)(NSInteger) = ^NSString *(NSInteger value) { return @(value).stringValue; };

    if (width > 0 && height > 0) {
        [ini setValue:number(width) forKey:@"Width" inSection:@"Display"];
        [ini setValue:number(height) forKey:@"Height" inSection:@"Display"];
    }
    [ini setValue:settings.aspectRatio forKey:@"AspectRatio" inSection:@"Display"];
    [ini setValue:number(settings.brightness) forKey:@"Brightness" inSection:@"Display"];
    [ini setValue:number(settings.contrast) forKey:@"Contrast" inSection:@"Display"];
    [ini setValue:number(settings.overallQuality) forKey:@"OverallQuality" inSection:@"Settings"];
    [ini setValue:number(settings.antiAliasing) forKey:@"AntiAliasing" inSection:@"Settings"];
    /* A preset's own values unless Custom (see -setOverallQuality:). */
    [ini setValue:number(settings.shadows) forKey:@"Shadows" inSection:@"Settings"];
    [ini setValue:number(settings.environmentMap) forKey:@"EnvironmentMap" inSection:@"Settings"];
    [ini setValue:number(settings.motionBlur) forKey:@"MotionBlur" inSection:@"Settings"];
    [ini setValue:number(settings.ambientOcclusion) forKey:@"SSAO" inSection:@"Settings"];
    [ini setValue:number(settings.textures) forKey:@"Textures" inSection:@"Settings"];

    NSString *folder = self.path.stringByDeletingLastPathComponent;
    if (![NSFileManager.defaultManager createDirectoryAtPath:folder withIntermediateDirectories:YES
                                                   attributes:nil error:error])
        return NO;
    return [ini.text writeToFile:self.path atomically:YES encoding:NSWindowsCP1252StringEncoding error:error];
}

@end

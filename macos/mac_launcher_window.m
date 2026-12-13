/*
 * The launcher window (see mac_launcher_window.h). ARC.
 */
#import "mac_launcher_window.h"
#include "mac_recomplauncher.h"
#import "mac_game_window.h"
#import "mac_launch.h"
#import "mac_game_install.h"
#import "mac_game_drop_view.h"

/* The game's options list at most 40 resolutions (mac_host.m). */
#define MAX_RESOLUTIONS 40

static NSTextField *label(NSString *text) {
    NSTextField *field = [NSTextField labelWithString:text];
    field.alignment = NSTextAlignmentRight;
    return field;
}

static NSTextField *note(NSString *text) {
    NSTextField *field = [NSTextField wrappingLabelWithString:text];
    field.font = [NSFont systemFontOfSize:NSFont.smallSystemFontSize];
    field.textColor = NSColor.secondaryLabelColor;
    field.preferredMaxLayoutWidth = 380;
    return field;
}

static NSPopUpButton *popup(NSArray<NSString *> *titles, id target, SEL action) {
    NSPopUpButton *button = [[NSPopUpButton alloc] initWithFrame:NSZeroRect pullsDown:NO];
    [button addItemsWithTitles:titles];
    button.target = target;
    button.action = action;
    return button;
}

static NSButton *checkbox(NSString *title, id target, SEL action) {
    return [NSButton checkboxWithTitle:title target:target action:action];
}

static NSSlider *percent_slider(id target, SEL action) {
    NSSlider *slider = [NSSlider sliderWithValue:50 minValue:0 maxValue:100 target:target action:action];
    slider.numberOfTickMarks = 11;
    [slider.widthAnchor constraintGreaterThanOrEqualToConstant:220].active = YES;
    return slider;
}

/* Traffic from none to LAUNCHER_MAX_TRAFFIC_PERCENT in steps of 1 percent, a
 * tick every 100; dragging near 100 (the game's own) snaps to it
 * (trafficSliderMoved:). */
static NSSlider *traffic_slider(id target, SEL action) {
    NSSlider *slider = [NSSlider sliderWithValue:LAUNCHER_DEFAULT_TRAFFIC_PERCENT minValue:0
                                        maxValue:LAUNCHER_MAX_TRAFFIC_PERCENT target:target action:action];
    slider.numberOfTickMarks = LAUNCHER_MAX_TRAFFIC_PERCENT / 100 + 1;
    [slider.widthAnchor constraintGreaterThanOrEqualToConstant:380].active = YES;
    return slider;
}

/* The typed traffic percentage: whole numbers only; out-of-range values are
 * clamped by trafficFieldChanged:, not refused. */
static NSTextField *traffic_field(id target, SEL action) {
    NSNumberFormatter *format = [[NSNumberFormatter alloc] init];
    format.numberStyle = NSNumberFormatterNoStyle;
    format.allowsFloats = NO;
    NSTextField *field = [NSTextField textFieldWithString:@""];
    field.formatter = format;
    field.alignment = NSTextAlignmentRight;
    field.target = target;
    field.action = action;
    [field.widthAnchor constraintEqualToConstant:52].active = YES;
    return field;
}

/* One percent up or down per click. */
static NSStepper *traffic_stepper(id target, SEL action) {
    NSStepper *stepper = [[NSStepper alloc] init];
    stepper.minValue = 0;
    stepper.maxValue = LAUNCHER_MAX_TRAFFIC_PERCENT;
    stepper.increment = 1;
    stepper.valueWraps = NO;
    stepper.target = target;
    stepper.action = action;
    return stepper;
}

/* Within this many percent of 100 the slider lands on 100. */
#define TRAFFIC_SNAP_PERCENT 15

/* A tab page: rows of label and control, top aligned with a margin. */
static NSView *page(NSArray<NSArray<NSView *> *> *rows) {
    NSGridView *grid = [NSGridView gridViewWithViews:rows];
    grid.rowSpacing = 8;
    grid.columnSpacing = 10;
    grid.xPlacement = NSGridCellPlacementLeading;
    [grid columnAtIndex:0].xPlacement = NSGridCellPlacementTrailing;
    for (NSInteger i = 0; i < grid.numberOfRows; i++) {
        NSGridRow *row = [grid rowAtIndex:i];
        row.rowAlignment = NSGridRowAlignmentFirstBaseline;
        /* A row with one view spans both columns (notes, headings). */
        if (rows[i].count == 1) [row mergeCellsInRange:NSMakeRange(0, 2)];
    }
    grid.translatesAutoresizingMaskIntoConstraints = NO;
    NSView *container = [[NSView alloc] initWithFrame:NSZeroRect];
    [container addSubview:grid];
    [NSLayoutConstraint activateConstraints:@[
        [grid.topAnchor constraintEqualToAnchor:container.topAnchor constant:16],
        [grid.leadingAnchor constraintEqualToAnchor:container.leadingAnchor constant:16],
        [grid.trailingAnchor constraintLessThanOrEqualToAnchor:container.trailingAnchor constant:-16],
        [grid.bottomAnchor constraintLessThanOrEqualToAnchor:container.bottomAnchor constant:-16],
    ]];
    return container;
}


@implementation LauncherWindowController {
    LauncherSettings *_settings;
    LauncherChoice _choice;

    /* Game */
    NSTextField *_gameStatus;
    GameDropView *_gameDrop;
    NSProgressIndicator *_gameMoving;
    NSButton *_playButton;
    NSButton *_splitButton;
    NSPopUpButton *_serverPopup;
    NSTextField *_customServerField;
    NSTextField *_serverNote;
    NSButton *_skipIntroBox;
    NSPopUpButton *_windowPopup;
    NSPopUpButton *_padPopup;
    NSButton *_showAtStartBox;

    /* Players */
    NSPopUpButton *_playersPopup;
    NSMutableArray<NSTextField *> *_nameFields;   /* players 2..LAUNCHER_MAX_PLAYERS */
    NSButton *_newLoginsBox;

    /* Tweaks */
    NSButton *_clearMusicBox;
    NSButton *_noPaintShopsBox;
    NSButton *_keepSpeedDriveThroughsBox;
    NSButton *_noDriveThroughSlowmoBox;
    NSSlider *_trafficSlider;
    NSTextField *_trafficField;
    NSStepper *_trafficStepper;
    NSButton *_trafficNearbyBox;
    NSButton *_trafficCloseBox;

    /* Graphics */
    NSPopUpButton *_graphicsForPopup;   /* one game / split screen */
    NSPopUpButton *_resolutionPopup;
    NSPopUpButton *_aspectPopup;
    NSPopUpButton *_qualityPopup;
    NSPopUpButton *_shadowsPopup;
    NSPopUpButton *_motionBlurPopup;
    NSPopUpButton *_texturesPopup;
    NSButton *_environmentMapBox;
    NSButton *_ambientOcclusionBox;
    NSPopUpButton *_antiAliasingPopup;
    NSSlider *_brightnessSlider;
    NSSlider *_contrastSlider;
}

- (instancetype)initWithSettings:(LauncherSettings *)settings {
    NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 640, 560)
                                                   styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
                                                     backing:NSBackingStoreBuffered
                                                       defer:YES];
    window.title = @"Burnout Paradise";
    if ((self = [super initWithWindow:window])) {
        _settings = settings;
        window.delegate = self;
        [self buildContent];
        [self loadSettings];
        [window center];
    }
    return self;
}

- (BOOL)newLogins {
    return _newLoginsBox.state == NSControlStateValueOn;
}

/* --- building ----------------------------------------------------------- */

- (void)buildContent {
    NSTabView *tabs = [[NSTabView alloc] initWithFrame:NSZeroRect];
    for (NSArray *tab in @[ @[ @"Game", [self gamePage] ], @[ @"Split Screen", [self playersPage] ],
                            @[ @"Graphics", [self graphicsPage] ], @[ @"Tweaks", [self tweaksPage] ] ]) {
        NSTabViewItem *item = [[NSTabViewItem alloc] initWithIdentifier:tab[0]];
        item.label = tab[0];
        item.view = tab[1];
        [tabs addTabViewItem:item];
    }

    NSButton *quit = [NSButton buttonWithTitle:@"Quit" target:self action:@selector(quit:)];
    quit.keyEquivalent = @"\033";
    _splitButton = [NSButton buttonWithTitle:@"Play Split Screen" target:self action:@selector(playSplitScreen:)];
    _playButton = [NSButton buttonWithTitle:@"Play" target:self action:@selector(play:)];
    _playButton.keyEquivalent = @"\r";
    NSStackView *buttons = [NSStackView stackViewWithViews:@[ quit, _splitButton, _playButton ]];

    NSView *content = self.window.contentView;
    for (NSView *view in @[ tabs, buttons ]) {
        view.translatesAutoresizingMaskIntoConstraints = NO;
        [content addSubview:view];
    }
    [NSLayoutConstraint activateConstraints:@[
        [tabs.topAnchor constraintEqualToAnchor:content.topAnchor constant:12],
        [tabs.leadingAnchor constraintEqualToAnchor:content.leadingAnchor constant:12],
        [tabs.trailingAnchor constraintEqualToAnchor:content.trailingAnchor constant:-12],
        [buttons.topAnchor constraintEqualToAnchor:tabs.bottomAnchor constant:12],
        [buttons.trailingAnchor constraintEqualToAnchor:content.trailingAnchor constant:-16],
        [buttons.bottomAnchor constraintEqualToAnchor:content.bottomAnchor constant:-16],
        [content.widthAnchor constraintGreaterThanOrEqualToConstant:640],
    ]];
}

- (NSView *)gamePage {
    _gameStatus = [NSTextField labelWithString:@""];
    _gameMoving = [[NSProgressIndicator alloc] initWithFrame:NSZeroRect];
    _gameMoving.style = NSProgressIndicatorStyleSpinning;
    _gameMoving.controlSize = NSControlSizeSmall;
    _gameMoving.displayedWhenStopped = NO;
    NSStackView *status = [NSStackView stackViewWithViews:@[ _gameStatus, _gameMoving ]];
    _gameDrop = [[GameDropView alloc] initWithFrame:NSZeroRect];
    _gameDrop.message = @"Drag the Burnout Paradise folder (the one with BurnoutParadise.exe) here, "
                        @"or click to choose it. It is moved into this app.";
    [_gameDrop.widthAnchor constraintEqualToConstant:380].active = YES;
    __weak LauncherWindowController *weakSelf = self;
    _gameDrop.onFolder = ^(NSURL *folder) { [weakSelf moveGameFrom:folder]; };

    _serverPopup = popup(@[ [NSString stringWithFormat:@"Public: %@", LauncherPublicServer],
                            @"This Mac (split screen only)", @"Other server:", @"Offline" ],
                         self, @selector(serverChanged:));
    _customServerField = [NSTextField textFieldWithString:@""];
    _customServerField.placeholderString = @"host or host:port";
    _customServerField.delegate = self;
    [_customServerField.widthAnchor constraintEqualToConstant:160].active = YES;
    NSStackView *server = [NSStackView stackViewWithViews:@[ _serverPopup, _customServerField ]];
    _serverNote = note(@"");

    _skipIntroBox = checkbox(@"Skip the intro videos", self, @selector(optionChanged:));
    _windowPopup = popup(@[ @"As last time", @"Window", @"Full screen" ], self, @selector(optionChanged:));
    NSMutableArray *pads = [NSMutableArray array];
    for (int i = 1; i <= LAUNCHER_MAX_PLAYERS; i++) [pads addObject:[NSString stringWithFormat:@"Controller %d", i]];
    [pads addObject:@"None (keyboard)"];
    _padPopup = popup(pads, self, @selector(optionChanged:));
    _showAtStartBox = checkbox(@"Show this launcher when the game starts", self, @selector(optionChanged:));

    return page(@[
        @[ label(@"Game:"), status ],
        @[ NSGridCell.emptyContentView, _gameDrop ],
        @[ label(@"Online server:"), server ],
        @[ NSGridCell.emptyContentView, _serverNote ],
        @[ label(@"Start:"), _skipIntroBox ],
        @[ label(@"Window:"), _windowPopup ],
        @[ label(@"Controller:"), _padPopup ],
        @[ NSGridCell.emptyContentView, note(@"Window and controller are for Play. With Play Split Screen every "
                                             @"copy gets its own tile of the screen and controller n goes to player n.") ],
        @[ label(@"Launcher:"), _showAtStartBox ],
        @[ NSGridCell.emptyContentView, note(@"Hold Option while the game starts to see the launcher again.") ],
    ]);
}

- (NSView *)playersPage {
    NSMutableArray *counts = [NSMutableArray array];
    for (NSUInteger i = 2; i <= LAUNCHER_MAX_PLAYERS; i++) [counts addObject:@(i).stringValue];
    _playersPopup = popup(counts, self, @selector(playersChanged:));

    NSMutableArray<NSArray<NSView *> *> *rows = [NSMutableArray arrayWithArray:@[
        @[ label(@"Players:"), _playersPopup ],
        @[ label(@"Player 1:"), [NSTextField labelWithString:@"your account (sign in in the game)"] ],
    ]];
    _nameFields = [NSMutableArray array];
    for (NSUInteger player = 2; player <= LAUNCHER_MAX_PLAYERS; player++) {
        NSTextField *field = [NSTextField textFieldWithString:@""];
        field.delegate = self;
        field.tag = (NSInteger)player;
        [field.widthAnchor constraintEqualToConstant:180].active = YES;
        [_nameFields addObject:field];
        [rows addObject:@[ label([NSString stringWithFormat:@"Player %lu:", (unsigned long)player]), field ]];
    }
    _newLoginsBox = checkbox(@"Ask the server for new logins for players 2 and up", nil, nil);
    [rows insertObject:@[ NSGridCell.emptyContentView,
                          note(@"The group stays as set here for every Play Split Screen; Play still starts one game.") ]
               atIndex:1];
    [rows addObjectsFromArray:@[
        @[ NSGridCell.emptyContentView,
           note(@"Players 2 and up sign in by themselves as companions of player 1's account, with the names "
                @"above (3 to 16 letters, digits, _ or -). An empty name, or one another player already has, "
                @"becomes <player 1's name>-<n>. A changed name renames that player's account on the server.") ],
        @[ NSGridCell.emptyContentView, _newLoginsBox ],
    ]];
    return page(rows);
}

- (NSView *)tweaksPage {
    _clearMusicBox = checkbox(@"Never muffle the music", self, @selector(tweaksChanged:));
    _noPaintShopsBox = checkbox(@"Paint shops keep my car's colour", self, @selector(tweaksChanged:));
    _keepSpeedDriveThroughsBox = checkbox(@"Drive-throughs keep my speed", self, @selector(tweaksChanged:));
    _noDriveThroughSlowmoBox = checkbox(@"No slow motion at drive-throughs", self, @selector(tweaksChanged:));
    _trafficSlider = traffic_slider(self, @selector(trafficSliderMoved:));
    _trafficField = traffic_field(self, @selector(trafficFieldChanged:));
    _trafficStepper = traffic_stepper(self, @selector(trafficStepped:));
    NSStackView *traffic = [NSStackView stackViewWithViews:@[ _trafficSlider, _trafficField, label(@"%"), _trafficStepper ]];
    traffic.spacing = 6;
    _trafficNearbyBox = checkbox(@"Keep the traffic near me", self, @selector(tweaksChanged:));
    _trafficCloseBox = checkbox(@"Add traffic around me, out of sight", self, @selector(tweaksChanged:));
    return page(@[
        @[ label(@"Sound:"), _clearMusicBox ],
        @[ NSGridCell.emptyContentView, note(@"The game muffles the music behind some cars, such as the Krieger Pioneer.") ],
        @[ label(@"Driving:"), _noPaintShopsBox ],
        @[ NSGridCell.emptyContentView, note(@"Driving through a paint shop no longer repaints the car. Gas stations, "
                                              @"auto repair and junkyards work as usual.") ],
        @[ NSGridCell.emptyContentView, _keepSpeedDriveThroughsBox ],
        @[ NSGridCell.emptyContentView, note(@"Gas stations, auto repair and paint shops still refill, repair and paint, "
                                              @"but no longer move the car or set its speed (the game holds it to at "
                                              @"least 60 mph).") ],
        @[ NSGridCell.emptyContentView, _noDriveThroughSlowmoBox ],
        @[ NSGridCell.emptyContentView, note(@"Gas stations, auto repair and paint shops skip their slow-motion camera "
                                              @"shot. This also keeps your speed.") ],
        @[ label(@"Traffic:"), traffic ],
        @[ NSGridCell.emptyContentView, note(@"100% is the game's own traffic, which follows the time of day. 0% empties "
                                              @"the roads; above 100% goes past the game's own limit, up to 400 cars at "
                                              @"once. Applies to every player in split screen.") ],
        @[ NSGridCell.emptyContentView, _trafficNearbyBox ],
        @[ NSGridCell.emptyContentView, note(@"Roads within about 100 m of you get twice the cars and roads beyond "
                                              @"250 m a quarter, so more of the 400 cars are where you can see them. "
                                              @"Experimental.") ],
        @[ NSGridCell.emptyContentView, _trafficCloseBox ],
        @[ NSGridCell.emptyContentView, note(@"Fills the roads 30 to 200 m behind the camera up to the traffic setting, "
                                              @"so you never see a car appear. Experimental.") ],
    ]);
}

- (NSView *)graphicsPage {
    _graphicsForPopup = popup(@[ @"Play (one game)", @"Play Split Screen" ], self, @selector(graphicsTargetChanged:));
    _resolutionPopup = popup(@[], self, @selector(graphicsChanged:));
    _aspectPopup = popup(GameGraphicsSettings.aspectRatios, self, @selector(graphicsChanged:));
    _qualityPopup = popup(@[ @"Low", @"Medium", @"High", @"Custom" ], self, @selector(graphicsChanged:));
    NSArray *levels = @[ @"Low", @"Medium", @"High" ];
    _shadowsPopup = popup(levels, self, @selector(graphicsChanged:));
    _motionBlurPopup = popup(levels, self, @selector(graphicsChanged:));
    _texturesPopup = popup(levels, self, @selector(graphicsChanged:));
    _environmentMapBox = checkbox(@"Environment reflections", self, @selector(graphicsChanged:));
    _ambientOcclusionBox = checkbox(@"Ambient occlusion (SSAO)", self, @selector(graphicsChanged:));
    _antiAliasingPopup = popup(@[ @"Off", @"2x", @"4x", @"8x" ], self, @selector(graphicsChanged:));
    for (NSInteger i = 0; i < 4; i++) [_antiAliasingPopup itemAtIndex:i].tag = i ? 1 << i : 0;
    _brightnessSlider = percent_slider(self, @selector(graphicsChanged:));
    _contrastSlider = percent_slider(self, @selector(graphicsChanged:));
    NSButton *reset = [NSButton buttonWithTitle:@"Reset to suggested" target:self action:@selector(resetGraphics:)];

    return page(@[
        @[ label(@"Settings for:"), _graphicsForPopup ],
        @[ label(@"Resolution:"), _resolutionPopup ],
        @[ label(@"Aspect ratio:"), _aspectPopup ],
        @[ label(@"Quality:"), _qualityPopup ],
        @[ label(@"Shadows:"), _shadowsPopup ],
        @[ label(@"Motion blur:"), _motionBlurPopup ],
        @[ label(@"Textures:"), _texturesPopup ],
        @[ NSGridCell.emptyContentView, _environmentMapBox ],
        @[ NSGridCell.emptyContentView, _ambientOcclusionBox ],
        @[ label(@"Anti-aliasing:"), _antiAliasingPopup ],
        @[ label(@"Brightness:"), _brightnessSlider ],
        @[ label(@"Contrast:"), _contrastSlider ],
        @[ NSGridCell.emptyContentView, reset ],
    ]);
}

/* --- settings into controls ------------------------------------------- */

- (void)loadSettings {
    [self showGameFolder];
    [_serverPopup selectItemAtIndex:_settings.server];
    _customServerField.stringValue = _settings.customServer;
    _skipIntroBox.state = _settings.skipIntro ? NSControlStateValueOn : NSControlStateValueOff;
    _clearMusicBox.state = _settings.clearMusic ? NSControlStateValueOn : NSControlStateValueOff;
    _noPaintShopsBox.state = _settings.noPaintShops ? NSControlStateValueOn : NSControlStateValueOff;
    _keepSpeedDriveThroughsBox.state = _settings.keepSpeedDriveThroughs ? NSControlStateValueOn : NSControlStateValueOff;
    _noDriveThroughSlowmoBox.state = _settings.noDriveThroughSlowmo ? NSControlStateValueOn : NSControlStateValueOff;
    [self showTrafficPercent:_settings.trafficPercent];
    _trafficNearbyBox.state = _settings.trafficNearby ? NSControlStateValueOn : NSControlStateValueOff;
    _trafficCloseBox.state = _settings.trafficClose ? NSControlStateValueOn : NSControlStateValueOff;
    [_windowPopup selectItemAtIndex:_settings.windowMode];
    [_padPopup selectItemAtIndex:_settings.padSlot ? (NSInteger)_settings.padSlot - 1 : LAUNCHER_MAX_PLAYERS];
    _showAtStartBox.state = _settings.showAtStart ? NSControlStateValueOn : NSControlStateValueOff;
    [_playersPopup selectItemAtIndex:(NSInteger)_settings.splitPlayerCount - 2];
    [_graphicsForPopup selectItemAtIndex:_settings.lastPlayedSplitScreen ? 1 : 0];
    for (NSTextField *field in _nameFields) {
        field.stringValue = [_settings nameForPlayer:(NSUInteger)field.tag];
        [self markName:field];
    }
    [self updatePlayerControls];
}

/* The game is in the app or was passed in, or the drop box asks for it. */
- (void)showGameFolder {
    BOOL passed = GameInstall.gameFolderFromEnvironment;
    BOOL installed = GameInstall.gameFolder != nil;
    NSString *passedFrom = mac_recomplauncher_active() ? @"chosen in RecompLauncher" : @"from PORT_GAME_FOLDER";
    _gameStatus.stringValue = passed ? passedFrom : installed ? @"in this app" : @"not in this app yet";
    _gameStatus.textColor = installed ? NSColor.labelColor : NSColor.systemRedColor;
    _gameStatus.toolTip = passed ? GameInstall.gameFolder : GameInstall.destination;
    _gameDrop.hidden = installed;
}

- (void)moveGameFrom:(NSURL *)folder {
    _gameDrop.enabled = NO;
    _playButton.enabled = NO;
    _splitButton.enabled = NO;
    _gameStatus.stringValue = @"moving the game into this app…";
    _gameStatus.textColor = NSColor.labelColor;
    [_gameMoving startAnimation:nil];
    [GameInstall moveGameFrom:folder done:^(NSError *error) {
        [self->_gameMoving stopAnimation:nil];
        self->_gameDrop.enabled = YES;
        self->_playButton.enabled = YES;
        self->_splitButton.enabled = YES;
        [self showGameFolder];
        if (error) [self complain:@"The game was not moved" detail:error.localizedDescription];
    }];
}

/* Everything that depends on the split-screen count or the server. */
- (void)updatePlayerControls {
    NSUInteger players = _settings.splitPlayerCount;
    for (NSTextField *field in _nameFields) field.enabled = (NSUInteger)field.tag <= players;
    [_graphicsForPopup itemAtIndex:1].title =
        [NSString stringWithFormat:@"Play Split Screen (each of %lu copies)", (unsigned long)players];
    _customServerField.enabled = _settings.server == LauncherServerCustom;
    switch (_settings.server) {
        case LauncherServerLocal:
            _serverNote.stringValue = @"Play Split Screen starts a server on this Mac and stops it after. "
                                      @"Play can't use it: pick Other server: 127.0.0.1 with a server you run yourself.";
            break;
        case LauncherServerOff:
            _serverNote.stringValue = @"Online play is off. Play Split Screen needs a server.";
            break;
        default:
            _serverNote.stringValue = @"";
            break;
    }
    [self loadGraphics];
}

/* The player count the Graphics tab shows: 1, or the split-screen copies. */
- (NSUInteger)graphicsPlayers {
    return _graphicsForPopup.indexOfSelectedItem == 1 ? _settings.splitPlayerCount : 1;
}

- (void)graphicsTargetChanged:(id)sender {
    [self loadGraphics];
}

- (void)loadGraphics {
    GameGraphicsSettings *graphics = [_settings graphicsForPlayerCount:[self graphicsPlayers]];
    [self fillResolutionsSelecting:graphics];
    [_aspectPopup selectItemWithTitle:graphics.aspectRatio];
    [_qualityPopup selectItemAtIndex:graphics.overallQuality];
    [self showEffects:graphics];
    if (![_antiAliasingPopup selectItemWithTag:graphics.antiAliasing]) [_antiAliasingPopup selectItemAtIndex:0];
    _brightnessSlider.integerValue = graphics.brightness;
    _contrastSlider.integerValue = graphics.contrast;
}

/* The effect controls: the preset's values, editable under Custom only. */
- (void)showEffects:(GameGraphicsSettings *)graphics {
    [_shadowsPopup selectItemAtIndex:graphics.shadows];
    [_motionBlurPopup selectItemAtIndex:graphics.motionBlur];
    [_texturesPopup selectItemAtIndex:graphics.textures];
    _environmentMapBox.state = graphics.environmentMap ? NSControlStateValueOn : NSControlStateValueOff;
    _ambientOcclusionBox.state = graphics.ambientOcclusion ? NSControlStateValueOn : NSControlStateValueOff;
    [self updateCustomControls];
}

/* The sizes the game will offer for this screen or tile (mac_host.m gives
 * it the same list), "fill" first. */
- (void)fillResolutionsSelecting:(GameGraphicsSettings *)graphics {
    NSUInteger players = [self graphicsPlayers];
    NSScreen *screen = NSScreen.mainScreen;
    NSSize points = players > 1 ? GameTileFrame(screen, 1, (unsigned)players).size : screen.frame.size;
    uint32_t sizes[2 * MAX_RESOLUTIONS];
    NSSize fill = NSZeroSize;
    uint32_t count = GameDisplayModes(points, screen.backingScaleFactor, sizes, MAX_RESOLUTIONS, &fill);

    [_resolutionPopup removeAllItems];
    NSString *fillTitle = [NSString stringWithFormat:@"Fill the %@ (%.0f x %.0f)", players > 1 ? @"tile" : @"screen",
                                                     fill.width, fill.height];
    [_resolutionPopup addItemWithTitle:fillTitle];
    _resolutionPopup.lastItem.representedObject = [NSValue valueWithSize:NSZeroSize];
    BOOL found = graphics.width == 0;
    for (uint32_t i = 0; i < count; i++) {
        NSSize size = NSMakeSize(sizes[2 * i], sizes[2 * i + 1]);
        [_resolutionPopup addItemWithTitle:[NSString stringWithFormat:@"%.0f x %.0f", size.width, size.height]];
        _resolutionPopup.lastItem.representedObject = [NSValue valueWithSize:size];
        if (size.width == graphics.width && size.height == graphics.height) {
            [_resolutionPopup selectItem:_resolutionPopup.lastItem];
            found = YES;
        }
    }
    if (!found) {
        /* Saved for a bigger screen: offer it, the game may not. */
        [_resolutionPopup addItemWithTitle:[NSString stringWithFormat:@"%ld x %ld (saved)", (long)graphics.width,
                                                                       (long)graphics.height]];
        _resolutionPopup.lastItem.representedObject = [NSValue valueWithSize:NSMakeSize(graphics.width, graphics.height)];
        [_resolutionPopup selectItem:_resolutionPopup.lastItem];
    } else if (graphics.width == 0) {
        [_resolutionPopup selectItemAtIndex:0];
    }
}

/* The preset decides these unless the quality is Custom. */
- (void)updateCustomControls {
    BOOL custom = _qualityPopup.indexOfSelectedItem == GameQualityCustom;
    for (NSControl *control in @[ _shadowsPopup, _motionBlurPopup, _texturesPopup, _environmentMapBox, _ambientOcclusionBox ])
        control.enabled = custom;
}

/* --- controls into settings --------------------------------------------- */

- (void)serverChanged:(id)sender {
    _settings.server = (LauncherServer)_serverPopup.indexOfSelectedItem;
    [self updatePlayerControls];
    if (_settings.server == LauncherServerCustom) [self.window makeFirstResponder:_customServerField];
}

- (void)optionChanged:(id)sender {
    _settings.skipIntro = _skipIntroBox.state == NSControlStateValueOn;
    _settings.windowMode = (LauncherWindowMode)_windowPopup.indexOfSelectedItem;
    NSInteger pad = _padPopup.indexOfSelectedItem;
    _settings.padSlot = pad >= LAUNCHER_MAX_PLAYERS ? 0 : (NSUInteger)pad + 1;
    _settings.showAtStart = _showAtStartBox.state == NSControlStateValueOn;
}

- (void)playersChanged:(id)sender {
    _settings.splitPlayerCount = (NSUInteger)_playersPopup.indexOfSelectedItem + 2;
    [self updatePlayerControls];
}

- (void)tweaksChanged:(id)sender {
    _settings.clearMusic = _clearMusicBox.state == NSControlStateValueOn;
    _settings.noPaintShops = _noPaintShopsBox.state == NSControlStateValueOn;
    _settings.keepSpeedDriveThroughs = _keepSpeedDriveThroughsBox.state == NSControlStateValueOn;
    _settings.noDriveThroughSlowmo = _noDriveThroughSlowmoBox.state == NSControlStateValueOn;
    _settings.trafficNearby = _trafficNearbyBox.state == NSControlStateValueOn;
    _settings.trafficClose = _trafficCloseBox.state == NSControlStateValueOn;
}

- (void)trafficSliderMoved:(id)sender {
    NSInteger percent = lround(_trafficSlider.doubleValue);
    if (labs(percent - LAUNCHER_DEFAULT_TRAFFIC_PERCENT) <= TRAFFIC_SNAP_PERCENT) percent = LAUNCHER_DEFAULT_TRAFFIC_PERCENT;
    [self setTrafficPercent:percent];
}

- (void)trafficFieldChanged:(id)sender {
    [self setTrafficPercent:_trafficField.integerValue];
}

- (void)trafficStepped:(id)sender {
    [self setTrafficPercent:_trafficStepper.integerValue];
}

/* Stores the percentage (the settings clamp it) and shows what was stored. */
- (void)setTrafficPercent:(NSInteger)percent {
    _settings.trafficPercent = percent;
    [self showTrafficPercent:_settings.trafficPercent];
}

- (void)showTrafficPercent:(NSInteger)percent {
    _trafficSlider.integerValue = percent;
    _trafficField.integerValue = percent;
    _trafficStepper.integerValue = percent;
}

- (void)graphicsChanged:(id)sender {
    GameGraphicsSettings *graphics = [_settings graphicsForPlayerCount:[self graphicsPlayers]];
    NSSize size = [_resolutionPopup.selectedItem.representedObject sizeValue];
    graphics.width = (NSInteger)size.width;
    graphics.height = (NSInteger)size.height;
    graphics.aspectRatio = _aspectPopup.titleOfSelectedItem ?: @"Auto";
    /* The effect controls show what the preset gives; switching to Custom
     * starts from them. A preset sets them again. */
    graphics.shadows = _shadowsPopup.indexOfSelectedItem;
    graphics.motionBlur = _motionBlurPopup.indexOfSelectedItem;
    graphics.textures = _texturesPopup.indexOfSelectedItem;
    graphics.environmentMap = _environmentMapBox.state == NSControlStateValueOn;
    graphics.ambientOcclusion = _ambientOcclusionBox.state == NSControlStateValueOn;
    graphics.overallQuality = (GameQuality)_qualityPopup.indexOfSelectedItem;
    graphics.antiAliasing = _antiAliasingPopup.selectedTag;
    graphics.brightness = _brightnessSlider.integerValue;
    graphics.contrast = _contrastSlider.integerValue;
    [_settings setGraphics:graphics forPlayerCount:[self graphicsPlayers]];
    [self showEffects:graphics];
}

- (void)resetGraphics:(id)sender {
    NSUInteger players = [self graphicsPlayers];
    [_settings setGraphics:[GameGraphicsSettings defaultsForPlayerCount:players] forPlayerCount:players];
    [self loadGraphics];
}

- (void)controlTextDidChange:(NSNotification *)notification {
    NSTextField *field = notification.object;
    if (field == _customServerField) {
        _settings.customServer = field.stringValue;
        return;
    }
    [_settings setName:field.stringValue forPlayer:(NSUInteger)field.tag];
    [self markName:field];
}

/* Red while the server would refuse the name. */
- (void)markName:(NSTextField *)field {
    field.textColor = LauncherIsValidPlayerName(field.stringValue) ? NSColor.labelColor : NSColor.systemRedColor;
}

/* --- Play / Quit -------------------------------------------------------- */

- (void)complain:(NSString *)message detail:(NSString *)detail {
    NSAlert *alert = [[NSAlert alloc] init];
    alert.messageText = message;
    alert.informativeText = detail;
    [alert beginSheetModalForWindow:self.window completionHandler:nil];
}

/* Why the settings can't start one game (`split` NO) or the split-screen
 * group (YES), or nil. */
- (NSString *)problemForSplitScreen:(BOOL)split {
    if (!GameInstall.gameFolder)
        return @"Drag the game's folder onto the box in the Game tab first.";
    if (_settings.server == LauncherServerCustom && !_settings.customServer.length)
        return @"Type the other server's address in the Game tab.";
    if (!split && _settings.server == LauncherServerLocal)
        return @"This Mac's server is for split screen. For one game, pick Other server: 127.0.0.1 and run the server yourself.";
    if (split && _settings.server == LauncherServerOff)
        return @"Split screen plays through an online server: pick one in the Game tab.";
    if (!split) return nil;
    NSMutableSet<NSString *> *names = [NSMutableSet set];
    for (NSUInteger player = 2; player <= _settings.splitPlayerCount; player++) {
        NSString *name = [_settings nameForPlayer:player];
        if (!LauncherIsValidPlayerName(name))
            return [NSString stringWithFormat:@"Player %lu's name must be 3 to 16 letters, digits, _ or -, starting with a letter.",
                                              (unsigned long)player];
        if (name.length && [names containsObject:name.lowercaseString])
            return [NSString stringWithFormat:@"Two players are called %@.", name];
        if (name.length) [names addObject:name.lowercaseString];
    }
    return nil;
}

- (void)finishWith:(LauncherChoice)choice {
    [self.window makeFirstResponder:nil];   /* ends a text edit */
    NSString *problem = [self problemForSplitScreen:choice == LauncherChoicePlaySplitScreen];
    if (problem) {
        [self complain:@"Can't start yet" detail:problem];
        return;
    }
    _choice = choice;
    _settings.lastPlayedSplitScreen = choice == LauncherChoicePlaySplitScreen;
    [NSApp stopModal];
}

- (void)play:(id)sender {
    [self finishWith:LauncherChoicePlay];
}

- (void)playSplitScreen:(id)sender {
    [self finishWith:LauncherChoicePlaySplitScreen];
}

- (void)quit:(id)sender {
    [NSApp stopModal];
}

- (BOOL)windowShouldClose:(NSWindow *)window {
    [NSApp stopModal];
    return YES;
}

- (LauncherChoice)runModal {
    _choice = LauncherChoiceQuit;
    [NSApp activateIgnoringOtherApps:YES];
    [self.window makeKeyAndOrderFront:nil];
    [NSApp runModalForWindow:self.window];
    [self.window orderOut:nil];
    return _choice;
}

@end

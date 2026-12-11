/*
 * A drop box for a folder (see mac_game_drop_view.h). ARC.
 */
#import "mac_game_drop_view.h"

@implementation GameDropView {
    BOOL _highlighted;
}

- (instancetype)initWithFrame:(NSRect)frame {
    if ((self = [super initWithFrame:frame])) {
        _message = @"";
        _enabled = YES;
        [self registerForDraggedTypes:@[ NSPasteboardTypeFileURL ]];
    }
    return self;
}

- (NSSize)intrinsicContentSize {
    return NSMakeSize(NSViewNoIntrinsicMetric, 90);
}

- (void)setMessage:(NSString *)message {
    _message = [message copy];
    self.needsDisplay = YES;
}

- (void)setEnabled:(BOOL)enabled {
    _enabled = enabled;
    self.needsDisplay = YES;
}

- (void)drawRect:(NSRect)dirty {
    NSRect box = NSInsetRect(self.bounds, 2, 2);
    NSBezierPath *outline = [NSBezierPath bezierPathWithRoundedRect:box xRadius:10 yRadius:10];
    if (_highlighted) {
        [[NSColor.controlAccentColor colorWithAlphaComponent:0.15] setFill];
        [outline fill];
    }
    CGFloat dash[] = { 6, 4 };
    [outline setLineDash:dash count:2 phase:0];
    outline.lineWidth = 2;
    [(_highlighted ? NSColor.controlAccentColor : NSColor.tertiaryLabelColor) setStroke];
    [outline stroke];

    NSMutableParagraphStyle *centered = [[NSMutableParagraphStyle alloc] init];
    centered.alignment = NSTextAlignmentCenter;
    NSDictionary *style = @{
        NSFontAttributeName: [NSFont systemFontOfSize:NSFont.systemFontSize],
        NSForegroundColorAttributeName: _enabled ? NSColor.secondaryLabelColor : NSColor.tertiaryLabelColor,
        NSParagraphStyleAttributeName: centered,
    };
    NSRect text = NSInsetRect(box, 12, 0);
    CGFloat height = [_message boundingRectWithSize:text.size options:NSStringDrawingUsesLineFragmentOrigin
                                         attributes:style].size.height;
    text.origin.y += (text.size.height - height) / 2;
    text.size.height = height;
    [_message drawWithRect:text options:NSStringDrawingUsesLineFragmentOrigin attributes:style];
}

/* --- dragging ---------------------------------------------------------- */

- (NSURL *)folderIn:(id<NSDraggingInfo>)drag {
    NSArray<NSURL *> *urls = [drag.draggingPasteboard readObjectsForClasses:@[ NSURL.class ]
                                                                    options:@{NSPasteboardURLReadingFileURLsOnlyKey: @YES}];
    if (urls.count != 1) return nil;
    NSNumber *directory = nil;
    [urls[0] getResourceValue:&directory forKey:NSURLIsDirectoryKey error:NULL];
    return directory.boolValue ? urls[0] : nil;
}

- (NSDragOperation)draggingEntered:(id<NSDraggingInfo>)drag {
    if (!_enabled || ![self folderIn:drag]) return NSDragOperationNone;
    _highlighted = YES;
    self.needsDisplay = YES;
    return NSDragOperationMove;
}

- (void)draggingExited:(id<NSDraggingInfo>)drag {
    _highlighted = NO;
    self.needsDisplay = YES;
}

- (BOOL)performDragOperation:(id<NSDraggingInfo>)drag {
    _highlighted = NO;
    self.needsDisplay = YES;
    NSURL *folder = [self folderIn:drag];
    if (!_enabled || !folder || !self.onFolder) return NO;
    /* After the drag ends, so a long check doesn't hold up the Finder. */
    dispatch_async(dispatch_get_main_queue(), ^{ self.onFolder(folder); });
    return YES;
}

/* --- clicking ---------------------------------------------------------- */

- (void)mouseUp:(NSEvent *)event {
    if (!_enabled || !self.onFolder) return;
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.canChooseDirectories = YES;
    panel.canChooseFiles = NO;
    panel.message = @"Choose the folder that contains BurnoutParadise.exe";
    panel.prompt = @"Move Into App";
    [panel beginSheetModalForWindow:self.window completionHandler:^(NSModalResponse response) {
        if (response == NSModalResponseOK) self.onFolder(panel.URL);
    }];
}

@end

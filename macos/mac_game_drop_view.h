/*
 * A drop box for a folder: a dashed rounded box with a message. Dragging a
 * folder onto it, or clicking it and choosing one, hands the folder to
 * `onFolder`.
 *
 * No game code, no assets and no license data live in this file.
 */
#import <Cocoa/Cocoa.h>

NS_ASSUME_NONNULL_BEGIN

@interface GameDropView : NSView
@property(nonatomic, copy) NSString *message;
@property(nonatomic, copy, nullable) void (^onFolder)(NSURL *folder);
/* Off while a move runs: no drops, no clicks. */
@property(nonatomic) BOOL enabled;
@end

NS_ASSUME_NONNULL_END

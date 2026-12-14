#pragma once

#import <Foundation/Foundation.h>

NS_ASSUME_NONNULL_BEGIN

/// Native-test-only Hermes harness for the ubrn bridge.
///
/// iOS has no radio on the simulator, so what this proves is the bridge itself: the generated JSI
/// host objects install into a real Hermes runtime, and the image exports the owner-retention C
/// surface. Radio behaviour belongs to the device scene lane.
@interface BlengBridgeHarness : NSObject

/// Installs the three generated modules into a fresh Hermes runtime.
- (instancetype)init NS_DESIGNATED_INITIALIZER;

/// The image's UniFFI contract version, read through the C symbol the bridge also uses.
@property(nonatomic, readonly) NSInteger contractVersion;

/// `NativeBlengCore` and `NativeBlengFfi` exist as objects after installation.
@property(nonatomic, readonly) BOOL globalsInstalled;

/// `NativeBlengFfi` exposes the generated `nativeApple` constructor.
@property(nonatomic, readonly) BOOL nativeAppleExported;

/// `bleng_central_retain(0)` refuses a handle that is not a UniFFI object (a negative answer).
@property(nonatomic, readonly) BOOL retainRejectsInvalidHandle;

/// `bleng_central_retire` answers `not held` for a token nobody owns.
@property(nonatomic, readonly) BOOL retireReportsNothingHeld;

@end

NS_ASSUME_NONNULL_END

#import <React_RCTAppDelegate/RCTDefaultReactNativeFactoryDelegate.h>

NS_ASSUME_NONNULL_BEGIN

/**
 * The host's React Native factory delegate.
 *
 * It supplies the bundle URL and the app dependency provider. Engine ownership is the package's
 * business now: the ubrn TurboModule installs the JSI bindings and retains/retires the Rust owner
 * on teardown, so this host needs no lifecycle module of its own.
 */
@interface FormalReactNativeDelegate : RCTDefaultReactNativeFactoryDelegate
@end

NS_ASSUME_NONNULL_END

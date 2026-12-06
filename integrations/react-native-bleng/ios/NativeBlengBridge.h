#pragma once

#import <React/RCTBridgeModule.h>
#import <ReactCommon/RCTTurboModule.h>

/**
 * The iOS half of the ubrn bridge.
 *
 * The module exists only to install the generated JSI host objects into the running runtime and to
 * retain/retire the Rust owner across an engine teardown; every BLE decision lives in the image
 * (`backends/apple` and `bleng-ffi`). `getTurboModule:` returns a C++ module whose
 * method map does the work, so no Objective-C method carries a `jsi::Runtime`.
 */
@interface NativeBlengBridge : NSObject <RCTBridgeModule, RCTTurboModule>
@end

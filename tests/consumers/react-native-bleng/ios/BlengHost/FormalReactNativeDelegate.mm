#import "FormalReactNativeDelegate.h"

#import <React/RCTBridgeModule.h>
#import <React/RCTBundleURLProvider.h>
#import <ReactAppDependencyProvider/RCTAppDependencyProvider.h>

@implementation FormalReactNativeDelegate

- (instancetype)init
{
  if ((self = [super init])) {
    self.dependencyProvider = [RCTAppDependencyProvider new];
  }
  return self;
}

- (NSURL *_Nullable)sourceURLForBridge:(RCTBridge *)bridge
{
  return [self bundleURL];
}

- (NSURL *_Nullable)bundleURL
{
#if DEBUG
  return [[RCTBundleURLProvider sharedSettings] jsBundleURLForBundleRoot:@"index"];
#else
  return [[NSBundle mainBundle] URLForResource:@"main" withExtension:@"jsbundle"];
#endif
}

@end

/// Minimal file-based IPC bridge strictly inside the test host's `Documents/` container,
/// used by `sceneRunner.ts` to read host-pushed scene plans, exchange sequenced handoffs,
/// and publish run-scoped scene receipts.
@interface BlengSceneBridge : NSObject <RCTBridgeModule>
@end

@implementation BlengSceneBridge

RCT_EXPORT_MODULE(BlengSceneBridge)

+ (BOOL)requiresMainQueueSetup
{
  return NO;
}

- (dispatch_queue_t)methodQueue
{
  static dispatch_queue_t queue = nil;
  static dispatch_once_t onceToken;
  dispatch_once(&onceToken, ^{
    queue = dispatch_queue_create("dev.blengine.scene-bridge", DISPATCH_QUEUE_SERIAL);
  });
  return queue;
}

- (NSURL *_Nullable)resolveSafePath:(NSString *)relativePath error:(NSError **)error
{
  const unichar nulChar = 0;
  NSString *nulString = [NSString stringWithCharacters:&nulChar length:1];
  if (relativePath.length == 0 ||
      [relativePath hasPrefix:@"/"] ||
      [relativePath rangeOfString:@"\\" options:NSLiteralSearch].location != NSNotFound ||
      [relativePath rangeOfString:nulString options:NSLiteralSearch].location != NSNotFound ||
      [relativePath.pathComponents containsObject:@".."]) {
    if (error) {
      *error = [NSError errorWithDomain:@"BlengSceneBridge"
                                   code:1
                               userInfo:@{NSLocalizedDescriptionKey : @"unsafe relative path"}];
    }
    return nil;
  }
  NSURL *docs = [[[NSFileManager defaultManager] URLsForDirectory:NSDocumentDirectory
                                                        inDomains:NSUserDomainMask] firstObject];
  if (!docs) {
    if (error) {
      *error = [NSError errorWithDomain:@"BlengSceneBridge"
                                   code:2
                               userInfo:@{NSLocalizedDescriptionKey : @"Documents directory unavailable"}];
    }
    return nil;
  }
  NSFileManager *fm = [NSFileManager defaultManager];
  NSURL *root = [[docs URLByStandardizingPath] URLByResolvingSymlinksInPath];
  NSURL *standardized = [[root URLByAppendingPathComponent:relativePath] URLByStandardizingPath];
  if (!standardized) {
    if (error) {
      *error = [NSError errorWithDomain:@"BlengSceneBridge"
                                   code:1
                               userInfo:@{NSLocalizedDescriptionKey : @"unsafe relative path"}];
    }
    return nil;
  }
  NSString *rootPath = root.path;
  NSString *rootPrefix = [rootPath stringByAppendingString:@"/"];
  // Resolve symlinks from the nearest existing ancestor downward so neither existing symlinked
  // files nor non-existent files underneath a symlinked directory can escape Documents.
  // One `lstat` per component: mixing `fileExistsAtPath` (which follows links) with it would
  // misread a file created between the two calls as a dangling symlink.
  NSMutableArray<NSString *> *pendingComponents = [NSMutableArray array];
  NSURL *probe = standardized;
  NSDictionary *probeAttrs = nil;
  while (probe.path.length > 1) {
    NSError *probeError = nil;
    probeAttrs = [fm attributesOfItemAtPath:probe.path error:&probeError];
    if (probeAttrs != nil) {
      break;
    }
    BOOL missing = [probeError.domain isEqualToString:NSCocoaErrorDomain] &&
                    probeError.code == NSFileReadNoSuchFileError;
    if (!missing) {
      if (error) {
        *error = [NSError errorWithDomain:@"BlengSceneBridge"
                                     code:3
                                 userInfo:@{NSLocalizedDescriptionKey : @"cannot inspect scene path"}];
      }
      return nil;
    }
    [pendingComponents insertObject:probe.lastPathComponent atIndex:0];
    probe = [probe URLByDeletingLastPathComponent];
  }
  if ([probeAttrs[NSFileType] isEqualToString:NSFileTypeSymbolicLink]) {
    if (error) {
      *error = [NSError errorWithDomain:@"BlengSceneBridge"
                                   code:3
                               userInfo:@{NSLocalizedDescriptionKey : @"symlink not allowed in scene path"}];
    }
    return nil;
  }
  NSURL *resolved = [[probe URLByResolvingSymlinksInPath] URLByStandardizingPath];
  for (NSString *component in pendingComponents) {
    resolved = [resolved URLByAppendingPathComponent:component];
  }
  resolved = [resolved URLByStandardizingPath];
  NSString *targetPath = resolved.path;
  if ([targetPath isEqualToString:rootPath] || ![targetPath hasPrefix:rootPrefix]) {
    if (error) {
      *error = [NSError errorWithDomain:@"BlengSceneBridge"
                                   code:3
                               userInfo:@{NSLocalizedDescriptionKey : @"path escapes Documents"}];
    }
    return nil;
  }
  return resolved;
}

RCT_EXPORT_METHOD(readText:(NSString *)relativePath
                  resolver:(RCTPromiseResolveBlock)resolve
                  rejecter:(RCTPromiseRejectBlock)reject)
{
  NSError *error = nil;
  NSURL *target = [self resolveSafePath:relativePath error:&error];
  if (!target) {
    reject(@"E_PATH", error.localizedDescription, error);
    return;
  }
  BOOL isDir = NO;
  if (![[NSFileManager defaultManager] fileExistsAtPath:target.path isDirectory:&isDir] || isDir) {
    resolve([NSNull null]);
    return;
  }
  NSString *text = [NSString stringWithContentsOfURL:target encoding:NSUTF8StringEncoding error:&error];
  if (!text) {
    reject(@"E_READ", error.localizedDescription, error);
    return;
  }
  resolve(text);
}

RCT_EXPORT_METHOD(writeText:(NSString *)relativePath
                  content:(NSString *)content
                  resolver:(RCTPromiseResolveBlock)resolve
                  rejecter:(RCTPromiseRejectBlock)reject)
{
  NSError *error = nil;
  NSURL *target = [self resolveSafePath:relativePath error:&error];
  if (!target) {
    reject(@"E_PATH", error.localizedDescription, error);
    return;
  }
  NSURL *parent = [target URLByDeletingLastPathComponent];
  if (![[NSFileManager defaultManager] createDirectoryAtURL:parent
                                withIntermediateDirectories:YES
                                                 attributes:nil
                                                      error:&error]) {
    reject(@"E_MKDIR", error.localizedDescription, error);
    return;
  }
  if (![content writeToURL:target atomically:YES encoding:NSUTF8StringEncoding error:&error]) {
    reject(@"E_WRITE", error.localizedDescription, error);
    return;
  }
  resolve([NSNull null]);
}

RCT_EXPORT_METHOD(deletePath:(NSString *)relativePath
                  resolver:(RCTPromiseResolveBlock)resolve
                  rejecter:(RCTPromiseRejectBlock)reject)
{
  NSError *error = nil;
  NSURL *target = [self resolveSafePath:relativePath error:&error];
  if (!target) {
    reject(@"E_PATH", error.localizedDescription, error);
    return;
  }
  NSFileManager *fm = [NSFileManager defaultManager];
  if (![fm removeItemAtURL:target error:&error]) {
    BOOL missing = ([error.domain isEqualToString:NSCocoaErrorDomain] &&
                    error.code == NSFileNoSuchFileError) ||
                   ([error.domain isEqualToString:NSPOSIXErrorDomain] &&
                    error.code == ENOENT);
    if (!missing) {
      reject(@"E_DELETE", error.localizedDescription, error);
      return;
    }
  }
  resolve([NSNull null]);
}

RCT_EXPORT_METHOD(exists:(NSString *)relativePath
                  resolver:(RCTPromiseResolveBlock)resolve
                  rejecter:(RCTPromiseRejectBlock)reject)
{
  NSError *error = nil;
  NSURL *target = [self resolveSafePath:relativePath error:&error];
  if (!target) {
    reject(@"E_PATH", error.localizedDescription, error);
    return;
  }
  resolve(@([[NSFileManager defaultManager] fileExistsAtPath:target.path]));
}

@end

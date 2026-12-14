// The UIKit shell of the GPUI iPhone app: it adopts the scene lifecycle and hands the app to Rust
// (wheel-ios) once the scene exists, so the window gpui_ios opens attaches to it.
#import <UIKit/UIKit.h>

extern void wheel_ios_start(void);

@interface WheelSceneDelegate : UIResponder <UIWindowSceneDelegate>
@end

@implementation WheelSceneDelegate
- (void)scene:(UIScene *)scene
    willConnectToSession:(UISceneSession *)session
                 options:(UISceneConnectionOptions *)options {
    wheel_ios_start();
}
@end

@interface WheelAppDelegate : UIResponder <UIApplicationDelegate>
@end

@implementation WheelAppDelegate
- (UISceneConfiguration *)application:(UIApplication *)app
    configurationForConnectingSceneSession:(UISceneSession *)session
                                   options:(UISceneConnectionOptions *)options {
    UISceneConfiguration *config =
        [[UISceneConfiguration alloc] initWithName:@"Default" sessionRole:session.role];
    config.delegateClass = [WheelSceneDelegate class];
    return config;
}
@end

int main(int argc, char *argv[]) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass([WheelAppDelegate class]));
    }
}

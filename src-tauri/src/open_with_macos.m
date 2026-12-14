#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#include <stdlib.h>
#include <string.h>

char *agy_list_apps_for_file(const char *path) {
    @autoreleasepool {
        if (!path || path[0] == '\0') {
            return NULL;
        }
        NSString *nsPath = [NSString stringWithUTF8String:path];
        if (!nsPath) {
            return NULL;
        }
        NSURL *fileURL = [NSURL fileURLWithPath:nsPath];
        NSWorkspace *ws = [NSWorkspace sharedWorkspace];
        NSFileManager *fm = [NSFileManager defaultManager];

        NSURL *defaultURL = [ws URLForApplicationToOpenURL:fileURL];
        NSString *defaultPath = defaultURL ? defaultURL.path : nil;

        NSArray<NSURL *> *urls = nil;
        if (@available(macOS 12.0, *)) {
            urls = [ws URLsForApplicationsToOpenURL:fileURL];
        } else if (defaultURL) {
            urls = @[ defaultURL ];
        }

        NSMutableArray<NSDictionary *> *apps = [NSMutableArray array];
        NSMutableSet<NSString *> *seen = [NSMutableSet set];

        for (NSURL *appURL in urls) {
            NSString *appPath = appURL.path;
            if (!appPath.length || [seen containsObject:appPath]) {
                continue;
            }
            if ([appPath containsString:@"/Library/Caches/"] ||
                [appPath containsString:@"/System/Library/CoreServices/"]) {
                continue;
            }
            [seen addObject:appPath];
            NSString *displayName = [fm displayNameAtPath:appPath];
            if ([displayName hasSuffix:@".app"]) {
                displayName = [displayName substringToIndex:displayName.length - 4];
            }
            if (!displayName.length) {
                displayName = appPath.lastPathComponent.stringByDeletingPathExtension;
            }
            [apps addObject:@{
                @"name" : displayName ?: @"",
                @"path" : appPath,
            }];
        }

        NSMutableDictionary *payload = [NSMutableDictionary dictionary];
        if (defaultPath.length) {
            payload[@"default_app"] = defaultPath;
        }
        payload[@"apps"] = apps;

        NSError *err = nil;
        NSData *data = [NSJSONSerialization dataWithJSONObject:payload options:0 error:&err];
        if (!data || err) {
            return NULL;
        }
        char *out = (char *)malloc(data.length + 1);
        if (!out) {
            return NULL;
        }
        memcpy(out, data.bytes, data.length);
        out[data.length] = '\0';
        return out;
    }
}

void agy_free_string(char *ptr) {
    if (ptr) {
        free(ptr);
    }
}

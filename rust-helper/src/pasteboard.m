#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#include <stdlib.h>
#include <string.h>

static NSPasteboard *clipboard(void) {
#ifdef TEST_PASTEBOARD
    return [NSPasteboard pasteboardWithName:@"LocalSendClipboardTest"];
#else
    return [NSPasteboard generalPasteboard];
#endif
}

static char *dup_nsstring(NSString *str) {
    if (!str) return NULL;
    const char *utf8 = [str UTF8String];
    if (!utf8) return NULL;
    return strdup(utf8);
}

static NSData *extract_image_data(NSPasteboard *pb, NSString **outExt, NSString **outMime) {
    NSArray<NSArray<NSString *> *> *directTypes = @[
        @[@"public.png", @"png", @"image/png"],
        @[@"public.jpeg", @"jpg", @"image/jpeg"],
        @[@"com.compuserve.gif", @"gif", @"image/gif"],
        @[@"org.webmproject.webp", @"webp", @"image/webp"],
        @[@"public.heic", @"heic", @"image/heic"],
    ];

    for (NSArray<NSString *> *entry in directTypes) {
        NSData *data = [pb dataForType:entry[0]];
        if (data && data.length > 0) {
            if (outExt) *outExt = entry[1];
            if (outMime) *outMime = entry[2];
            return data;
        }
    }

    // Fallback to TIFF -> PNG conversion (skip if RTF text is present, e.g. rich text copy)
    NSData *tiffData = [pb dataForType:@"public.tiff"];
    if (!tiffData || tiffData.length == 0) {
        tiffData = [pb dataForType:NSPasteboardTypeTIFF];
    }
    BOOL hasRtf = ([pb dataForType:@"public.rtf"] != nil);
    if (tiffData && tiffData.length > 0 && !hasRtf) {
        NSBitmapImageRep *rep = [NSBitmapImageRep imageRepWithData:tiffData];
        if (rep) {
            NSData *pngData = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
            if (pngData && pngData.length > 0) {
                if (outExt) *outExt = @"png";
                if (outMime) *outMime = @"image/png";
                return pngData;
            }
        }
    }
    return nil;
}

char *pb_inspect_json(void) {
    @autoreleasepool {
        NSPasteboard *pb = clipboard();
        NSMutableDictionary *res = [NSMutableDictionary dictionary];
        res[@"revision"] = @(pb.changeCount);

        // 1. Check copied files & folders from Finder
        NSDictionary *opts = @{ NSPasteboardURLReadingFileURLsOnlyKey: @YES };
        NSArray<NSURL *> *urls = [pb readObjectsForClasses:@[[NSURL class]] options:opts];
        NSMutableArray<NSString *> *paths = [NSMutableArray array];
        NSFileManager *fm = [NSFileManager defaultManager];
        NSUInteger fileCount = 0;
        NSUInteger dirCount = 0;

        if (urls && urls.count > 0) {
            for (NSURL *u in urls) {
                NSString *p = u.path;
                if (!p || p.length == 0) continue;
                BOOL isDir = NO;
                if ([fm fileExistsAtPath:p isDirectory:&isDir]) {
                    [paths addObject:p];
                    if (isDir) dirCount++;
                    else fileCount++;
                }
            }
        }

        if (urls.count != paths.count) {
            res[@"kind"] = @"missing";
            res[@"summary"] = @"Copied file unavailable";
        } else if (paths.count > 0) {
            res[@"paths"] = paths;
            res[@"fileCount"] = @(fileCount);
            res[@"dirCount"] = @(dirCount);
            if (paths.count == 1) {
                NSString *name = [paths[0] lastPathComponent];
                if (dirCount == 1) {
                    res[@"kind"] = @"folder";
                    res[@"summary"] = [NSString stringWithFormat:@"Folder · %@", name];
                } else {
                    res[@"kind"] = @"file";
                    res[@"summary"] = name;
                }
            } else {
                res[@"kind"] = @"files";
                if (dirCount > 0 && fileCount == 0) {
                    res[@"summary"] = [NSString stringWithFormat:@"%lu folders", (unsigned long)dirCount];
                } else if (dirCount > 0) {
                    res[@"summary"] = [NSString stringWithFormat:@"%lu items", (unsigned long)paths.count];
                } else {
                    res[@"summary"] = [NSString stringWithFormat:@"%lu files", (unsigned long)fileCount];
                }
            }
        } else {
            // 2. Check images (before plain text, because browsers/apps often place both image + URL/alt text)
            NSString *imgExt = nil;
            NSString *imgMime = nil;
            NSData *imgData = extract_image_data(pb, &imgExt, &imgMime);
            if (imgData && imgData.length > 0) {
                NSUInteger kb = imgData.length / 1024;
                if (kb < 1) kb = 1;
                res[@"kind"] = @"image";
                res[@"ext"] = imgExt ?: @"png";
                res[@"mime"] = imgMime ?: @"image/png";
                res[@"size"] = @(imgData.length);
                res[@"summary"] = [NSString stringWithFormat:@"Image (%@) · %lu KB",
                                   [(imgExt ?: @"png") uppercaseString], (unsigned long)kb];
            } else {
                // 3. Check plain text
                NSString *text = [pb stringForType:NSPasteboardTypeString];
                if (!text || text.length == 0) {
                    text = [pb stringForType:@"public.utf8-plain-text"];
                }
                if (text && text.length > 0) {
                    res[@"kind"] = @"text";
                    res[@"length"] = @(text.length);
                    res[@"summary"] = [NSString stringWithFormat:@"Text · %lu characters", (unsigned long)text.length];
                } else {
                    res[@"kind"] = @"empty";
                    res[@"summary"] = @"Empty clipboard";
                }
            }
        }

        NSError *err = nil;
        NSData *jsonData = [NSJSONSerialization dataWithJSONObject:res options:0 error:&err];
        if (!jsonData) {
            return strdup("{\"kind\":\"empty\",\"summary\":\"Empty clipboard\"}");
        }
        NSString *jsonStr = [[NSString alloc] initWithData:jsonData encoding:NSUTF8StringEncoding];
        return dup_nsstring(jsonStr);
    }
}

long pb_revision(void) {
    @autoreleasepool { return clipboard().changeCount; }
}

void *pb_image(size_t *length) {
    @autoreleasepool {
        NSData *data = extract_image_data(clipboard(), NULL, NULL);
        if (!data.length) return NULL;
        void *bytes = malloc(data.length);
        if (!bytes) return NULL;
        *length = data.length;
        return memcpy(bytes, data.bytes, data.length);
    }
}

char *pb_read_text(void) {
    @autoreleasepool {
        NSPasteboard *pb = clipboard();
        NSString *text = [pb stringForType:NSPasteboardTypeString];
        if (!text || text.length == 0) {
            text = [pb stringForType:@"public.utf8-plain-text"];
        }
        return dup_nsstring(text);
    }
}

void pb_free_str(char *s) {
    if (s) free(s);
}

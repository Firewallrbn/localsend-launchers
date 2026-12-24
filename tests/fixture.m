#import <AppKit/AppKit.h>

int main(int argc, const char **argv) {
    @autoreleasepool {
        NSPasteboard *pb = [NSPasteboard pasteboardWithName:@"LocalSendClipboardTest"];
        [pb clearContents];
        NSString *kind = @(argv[1]);
        if ([kind isEqual:@"clear"]) return 0;
        if ([kind isEqual:@"files"]) {
            NSMutableArray *urls = [NSMutableArray array];
            for (int i = 2; i < argc; i++) [urls addObject:[NSURL fileURLWithPath:@(argv[i])]];
            return ![pb writeObjects:urls];
        }
        if ([kind isEqual:@"text"]) return ![pb setString:@(argv[2]) forType:NSPasteboardTypeString];
        NSData *image = [NSData dataWithContentsOfFile:@(argv[2])];
        if ([kind isEqual:@"public.tiff"]) image = [[[NSImage alloc] initWithData:image] TIFFRepresentation];
        return ![pb setData:image forType:kind] || ![pb setString:@"Image caption" forType:NSPasteboardTypeString];
    }
}

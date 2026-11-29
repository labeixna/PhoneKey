// macOS clipboard (NSPasteboard) bridge for Phone Keyboard.
// Built with -fobjc-arc. Returned buffers are malloc'd and must be released with pk_clip_free.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#include <stdlib.h>
#include <string.h>

static uint8_t *copy_out(NSData *data, size_t *out_len) {
    if (data == nil || data.length == 0) {
        *out_len = 0;
        return NULL;
    }
    uint8_t *buf = malloc(data.length);
    if (buf == NULL) {
        *out_len = 0;
        return NULL;
    }
    memcpy(buf, data.bytes, data.length);
    *out_len = data.length;
    return buf;
}

void pk_clip_free(uint8_t *ptr) {
    free(ptr);
}

/// UTF-8 text. Returns 1 on success.
int32_t pk_clip_set_text(const uint8_t *utf8, size_t len) {
    @autoreleasepool {
        NSString *s = [[NSString alloc] initWithBytes:utf8 length:len encoding:NSUTF8StringEncoding];
        if (s == nil) return 0;
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        return [pb setString:s forType:NSPasteboardTypeString] ? 1 : 0;
    }
}

/// Returns malloc'd UTF-8 text or NULL when the pasteboard has no string.
uint8_t *pk_clip_get_text(size_t *out_len) {
    @autoreleasepool {
        NSString *s = [[NSPasteboard generalPasteboard] stringForType:NSPasteboardTypeString];
        if (s == nil) {
            *out_len = 0;
            return NULL;
        }
        return copy_out([s dataUsingEncoding:NSUTF8StringEncoding], out_len);
    }
}

/// Puts encoded image bytes (PNG/JPEG/HEIC/GIF/TIFF...) on the pasteboard.
/// Writes TIFF + PNG so that both Cocoa and web apps can paste it. Returns 1 on success, 0 if not an image.
int32_t pk_clip_set_image(const uint8_t *bytes, size_t len) {
    @autoreleasepool {
        NSData *data = [NSData dataWithBytes:bytes length:len];
        NSImage *image = [[NSImage alloc] initWithData:data];
        if (image == nil || !image.isValid) return 0;
        NSBitmapImageRep *rep = nil;
        for (NSImageRep *r in image.representations) {
            if ([r isKindOfClass:[NSBitmapImageRep class]]) {
                rep = (NSBitmapImageRep *)r;
                break;
            }
        }
        if (rep == nil) {
            NSData *tiff = image.TIFFRepresentation;
            if (tiff == nil) return 0;
            rep = [NSBitmapImageRep imageRepWithData:tiff];
            if (rep == nil) return 0;
        }
        NSData *png = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        NSData *tiff = image.TIFFRepresentation;
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        NSPasteboardItem *item = [[NSPasteboardItem alloc] init];
        if (png != nil) [item setData:png forType:NSPasteboardTypePNG];
        if (tiff != nil) [item setData:tiff forType:NSPasteboardTypeTIFF];
        return [pb writeObjects:@[ item ]] ? 1 : 0;
    }
}

/// Puts a file reference on the pasteboard (paste into Finder / Mail / chat apps attaches the file).
int32_t pk_clip_set_file(const uint8_t *path_utf8, size_t len) {
    @autoreleasepool {
        NSString *path = [[NSString alloc] initWithBytes:path_utf8 length:len encoding:NSUTF8StringEncoding];
        if (path == nil) return 0;
        NSURL *url = [NSURL fileURLWithPath:path];
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        return [pb writeObjects:@[ url ]] ? 1 : 0;
    }
}

/// Returns the pasteboard image, or NULL if there is no image.
/// Prefers PNG; when PNG would exceed max_bytes (large photos), returns JPEG (quality 0.9) instead.
/// *out_is_jpeg is set to 1 for JPEG. File references to images (copied in Finder) are ignored.
uint8_t *pk_clip_get_image(size_t max_bytes, int32_t *out_is_jpeg, size_t *out_len) {
    @autoreleasepool {
        *out_is_jpeg = 0;
        *out_len = 0;
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        NSData *png = [pb dataForType:NSPasteboardTypePNG];
        if (png != nil && png.length <= max_bytes) return copy_out(png, out_len);
        NSData *jpeg = [pb dataForType:@"public.jpeg"];
        if (jpeg != nil && jpeg.length <= max_bytes) {
            *out_is_jpeg = 1;
            return copy_out(jpeg, out_len);
        }
        NSData *source = png ?: [pb dataForType:NSPasteboardTypeTIFF];
        if (source == nil) return NULL;
        NSBitmapImageRep *rep = [NSBitmapImageRep imageRepWithData:source];
        if (rep == nil) return NULL;
        if (png == nil) {
            NSData *encoded = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
            if (encoded != nil && encoded.length <= max_bytes) return copy_out(encoded, out_len);
        }
        NSData *encoded = [rep representationUsingType:NSBitmapImageFileTypeJPEG
                                            properties:@{NSImageCompressionFactor : @0.9}];
        if (encoded == nil) return NULL;
        *out_is_jpeg = 1;
        return copy_out(encoded, out_len);
    }
}

/// Sends Cmd+V to the frontmost app. Requires Accessibility permission.
int32_t pk_clip_send_paste(void) {
    CGEventSourceRef src = CGEventSourceCreate(kCGEventSourceStateHIDSystemState);
    const CGKeyCode kV = 9; // kVK_ANSI_V
    CGEventRef down = CGEventCreateKeyboardEvent(src, kV, true);
    CGEventRef up = CGEventCreateKeyboardEvent(src, kV, false);
    if (down == NULL || up == NULL) {
        if (down) CFRelease(down);
        if (up) CFRelease(up);
        if (src) CFRelease(src);
        return 0;
    }
    CGEventSetFlags(down, kCGEventFlagMaskCommand);
    CGEventSetFlags(up, kCGEventFlagMaskCommand);
    CGEventPost(kCGHIDEventTap, down);
    CGEventPost(kCGHIDEventTap, up);
    CFRelease(down);
    CFRelease(up);
    if (src) CFRelease(src);
    return 1;
}

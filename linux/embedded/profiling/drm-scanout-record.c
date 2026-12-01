// Records every frame the display scans out for a while: what was on screen
// and when, without touching the application that draws it.
//
//   cc -O2 -o drm-scanout-record drm-scanout-record.c $(pkg-config --cflags --libs libdrm)
//   sudo ./drm-scanout-record <out.bin> <seconds> [/dev/dri/card0]
//
// It polls the framebuffer id of the primary plane of an active CRTC every
// 2 ms. When the id changes, a new frame is on screen: it maps that
// framebuffer's dma-buf, keeps a copy downsampled 4 times in each direction
// (one pixel of each 4 by 4 block) and the time it saw the change. The time
// includes the polling delay and the copy of the previous frame, so the
// intervals between frames are only roughly the display's.
//
// Root is needed for drmModeGetFB2 to hand out buffer handles. Only linear
// XRGB8888 and ARGB8888 framebuffers can be read.
//
// <out.bin> holds a header of u32 width and u32 height (of the downsampled
// frames), then for each frame a u64 time in nanoseconds (CLOCK_MONOTONIC),
// a u32 framebuffer id and width * height * 3 bytes of RGB.
// scanout_scan.py reads it.
#include <drm_fourcc.h>
#include <fcntl.h>
#include <linux/dma-buf.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

#define MAX_FRAMEBUFFERS 8
#define MAX_FRAMES_PER_SECOND 150

static int plane_type(int fd, uint32_t plane_id) {
    drmModeObjectPropertiesPtr props =
        drmModeObjectGetProperties(fd, plane_id, DRM_MODE_OBJECT_PLANE);
    int type = -1;
    for (uint32_t i = 0; props && i < props->count_props; i++) {
        drmModePropertyPtr prop = drmModeGetProperty(fd, props->props[i]);
        if (prop && strcmp(prop->name, "type") == 0) type = (int) props->prop_values[i];
        drmModeFreeProperty(prop);
    }
    drmModeFreeObjectProperties(props);
    return type;
}

static uint64_t now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t) t.tv_sec * 1000000000ull + (uint64_t) t.tv_nsec;
}

struct mapping {
    uint32_t fb;
    uint8_t *pixels;
    size_t size;
    uint32_t pitch;
    uint32_t offset;
    int dmabuf;
};

static void sync_dmabuf(int dmabuf, uint64_t flags) {
    if (dmabuf < 0) return;
    struct dma_buf_sync sync = { .flags = flags | DMA_BUF_SYNC_READ };
    ioctl(dmabuf, DMA_BUF_IOCTL_SYNC, &sync);
}

int main(int argc, char **argv) {
    if (argc < 3) {
        fprintf(stderr, "usage: %s <out.bin> <seconds> [drm device]\n", argv[0]);
        return 2;
    }
    const double seconds = atof(argv[2]);
    const char *device = argc > 3 ? argv[3] : "/dev/dri/card0";
    int fd = open(device, O_RDWR | O_CLOEXEC);
    if (fd < 0) { perror(device); return 1; }
    drmSetClientCap(fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1);

    drmModePlaneResPtr planes = drmModeGetPlaneResources(fd);
    if (!planes) { perror("drmModeGetPlaneResources"); return 1; }
    uint32_t primary = 0;
    for (uint32_t i = 0; i < planes->count_planes && !primary; i++) {
        drmModePlanePtr plane = drmModeGetPlane(fd, planes->planes[i]);
        if (plane && plane->crtc_id && plane_type(fd, plane->plane_id) == DRM_PLANE_TYPE_PRIMARY) {
            primary = plane->plane_id;
        }
        drmModeFreePlane(plane);
    }
    drmModeFreePlaneResources(planes);
    if (!primary) { fprintf(stderr, "no primary plane on an active CRTC\n"); return 1; }

    struct mapping maps[MAX_FRAMEBUFFERS];
    int map_count = 0;
    uint32_t width = 0, height = 0;
    const size_t capacity = (size_t) (seconds * MAX_FRAMES_PER_SECOND) + 16;
    size_t count = 0;
    uint8_t *frames = NULL;
    uint64_t *times = calloc(capacity, sizeof *times);
    uint32_t *ids = calloc(capacity, sizeof *ids);
    if (!times || !ids) { perror("calloc"); return 1; }

    const uint64_t end = now_ns() + (uint64_t) (seconds * 1e9);
    uint32_t last = 0;
    while (now_ns() < end && count < capacity) {
        drmModePlanePtr plane = drmModeGetPlane(fd, primary);
        const uint32_t fb_id = plane ? plane->fb_id : 0;
        drmModeFreePlane(plane);
        if (!fb_id || fb_id == last) { usleep(2000); continue; }
        const uint64_t seen = now_ns();
        last = fb_id;

        int m = -1;
        for (int i = 0; i < map_count; i++) if (maps[i].fb == fb_id) m = i;
        if (m < 0) {
            if (map_count == MAX_FRAMEBUFFERS) { fprintf(stderr, "more than %d framebuffers\n", MAX_FRAMEBUFFERS); return 1; }
            drmModeFB2Ptr fb = drmModeGetFB2(fd, fb_id);
            if (!fb || !fb->handles[0]) { fprintf(stderr, "no buffer handle: run as root\n"); return 1; }
            if ((fb->flags & DRM_MODE_FB_MODIFIERS) && fb->modifier != DRM_FORMAT_MOD_LINEAR) {
                fprintf(stderr, "framebuffer has modifier 0x%llx, only linear buffers can be read\n",
                        (unsigned long long) fb->modifier);
                return 1;
            }
            if (fb->pixel_format != DRM_FORMAT_XRGB8888 && fb->pixel_format != DRM_FORMAT_ARGB8888) {
                fprintf(stderr, "unsupported pixel format %.4s\n", (char *) &fb->pixel_format);
                return 1;
            }
            if (!width) {
                width = fb->width / 4;
                height = fb->height / 4;
                frames = malloc(capacity * (size_t) width * height * 3);
                if (!frames) { perror("malloc"); return 1; }
            }
            const size_t size = (size_t) fb->offsets[0] + (size_t) fb->pitches[0] * fb->height;
            int dmabuf = -1;
            uint8_t *pixels = MAP_FAILED;
            if (drmPrimeHandleToFD(fd, fb->handles[0], DRM_CLOEXEC, &dmabuf) == 0) {
                pixels = mmap(NULL, size, PROT_READ, MAP_SHARED, dmabuf, 0);
            }
            if (pixels == MAP_FAILED) { perror("mmap framebuffer"); return 1; }
            maps[map_count] = (struct mapping) {
                fb_id, pixels, size, fb->pitches[0], fb->offsets[0], dmabuf,
            };
            m = map_count++;
            drmModeFreeFB2(fb);
        }

        const struct mapping *src = &maps[m];
        uint8_t *dst = frames + count * (size_t) width * height * 3;
        sync_dmabuf(src->dmabuf, DMA_BUF_SYNC_START);
        for (uint32_t y = 0; y < height; y++) {
            const uint8_t *row = src->pixels + src->offset + (size_t) (y * 4 + 2) * src->pitch;
            for (uint32_t x = 0; x < width; x++) {
                // XRGB8888 is little-endian: bytes B, G, R, X.
                const uint8_t *px = row + (size_t) (x * 4 + 2) * 4;
                uint8_t *out = dst + ((size_t) y * width + x) * 3;
                out[0] = px[2];
                out[1] = px[1];
                out[2] = px[0];
            }
        }
        sync_dmabuf(src->dmabuf, DMA_BUF_SYNC_END);
        times[count] = seen;
        ids[count] = fb_id;
        count++;
    }

    FILE *out = fopen(argv[1], "wb");
    if (!out) { perror(argv[1]); return 1; }
    fwrite(&width, 4, 1, out);
    fwrite(&height, 4, 1, out);
    for (size_t i = 0; i < count; i++) {
        fwrite(&times[i], 8, 1, out);
        fwrite(&ids[i], 4, 1, out);
        fwrite(frames + i * (size_t) width * height * 3, 1, (size_t) width * height * 3, out);
    }
    fclose(out);
    for (int i = 0; i < map_count; i++) {
        munmap(maps[i].pixels, maps[i].size);
        if (maps[i].dmabuf >= 0) close(maps[i].dmabuf);
    }
    close(fd);
    fprintf(stderr, "%zu frames of %ux%u from %d framebuffers\n", count, width, height, map_count);
    return 0;
}

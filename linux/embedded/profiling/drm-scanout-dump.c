// Writes the framebuffer that the primary plane of an active CRTC scans out,
// at full resolution, as a binary PPM: a screenshot of what the display shows.
//
//   cc -O2 -o drm-scanout-dump drm-scanout-dump.c $(pkg-config --cflags --libs libdrm)
//   sudo ./drm-scanout-dump <out.ppm> [/dev/dri/card0]
//
// Root is needed for drmModeGetFB2 to hand out buffer handles. Only linear
// XRGB8888 and ARGB8888 framebuffers can be read.
#include <drm_fourcc.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/dma-buf.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

static int plane_type(int fd, uint32_t plane_id) {
    drmModeObjectPropertiesPtr props = drmModeObjectGetProperties(fd, plane_id, DRM_MODE_OBJECT_PLANE);
    int type = -1;
    for (uint32_t i = 0; props && i < props->count_props; i++) {
        drmModePropertyPtr prop = drmModeGetProperty(fd, props->props[i]);
        if (prop && strcmp(prop->name, "type") == 0) type = (int) props->prop_values[i];
        drmModeFreeProperty(prop);
    }
    drmModeFreeObjectProperties(props);
    return type;
}

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "Usage: %s <out.ppm> [drm device]\n", argv[0]);
        return 2;
    }
    const char *device = argc > 2 ? argv[2] : "/dev/dri/card0";
    int fd = open(device, O_RDWR | O_CLOEXEC);
    if (fd < 0) { perror(device); return 1; }
    drmSetClientCap(fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1);

    drmModePlaneResPtr planes = drmModeGetPlaneResources(fd);
    if (!planes) { perror("drmModeGetPlaneResources"); return 1; }
    uint32_t fb_id = 0;
    for (uint32_t i = 0; i < planes->count_planes && !fb_id; i++) {
        drmModePlanePtr plane = drmModeGetPlane(fd, planes->planes[i]);
        if (plane && plane->fb_id && plane->crtc_id && plane_type(fd, plane->plane_id) == DRM_PLANE_TYPE_PRIMARY) fb_id = plane->fb_id;
        drmModeFreePlane(plane);
    }
    if (!fb_id) { fprintf(stderr, "no primary plane is scanning out a framebuffer\n"); return 1; }

    drmModeFB2Ptr fb = drmModeGetFB2(fd, fb_id);
    if (!fb) { perror("drmModeGetFB2"); return 1; }
    if (!fb->handles[0]) { fprintf(stderr, "no buffer handle: run as root\n"); return 1; }
    if ((fb->flags & DRM_MODE_FB_MODIFIERS) && fb->modifier != DRM_FORMAT_MOD_LINEAR) {
        fprintf(stderr, "framebuffer has modifier 0x%llx, only linear buffers can be read\n", (unsigned long long) fb->modifier);
        return 1;
    }
    if (fb->pixel_format != DRM_FORMAT_XRGB8888 && fb->pixel_format != DRM_FORMAT_ARGB8888) {
        fprintf(stderr, "unsupported pixel format %.4s\n", (char *) &fb->pixel_format);
        return 1;
    }

    size_t size = (size_t) fb->offsets[0] + (size_t) fb->pitches[0] * fb->height;
    int dmabuf = -1;
    uint8_t *map = MAP_FAILED;
    if (drmPrimeHandleToFD(fd, fb->handles[0], DRM_CLOEXEC, &dmabuf) == 0) {
        map = mmap(NULL, size, PROT_READ, MAP_SHARED, dmabuf, 0);
    }
    if (map == MAP_FAILED) {
        struct drm_mode_map_dumb dumb = { .handle = fb->handles[0] };
        if (drmIoctl(fd, DRM_IOCTL_MODE_MAP_DUMB, &dumb) == 0) map = mmap(NULL, size, PROT_READ, MAP_SHARED, fd, dumb.offset);
        dmabuf = -1;
    }
    if (map == MAP_FAILED) { perror("mmap framebuffer"); return 1; }
    if (dmabuf >= 0) {
        struct dma_buf_sync sync = { .flags = DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ };
        ioctl(dmabuf, DMA_BUF_IOCTL_SYNC, &sync);
    }

    FILE *out = fopen(argv[1], "wb");
    if (!out) { perror(argv[1]); return 1; }
    fprintf(out, "P6\n%u %u\n255\n", fb->width, fb->height);
    uint8_t *row = malloc((size_t) fb->width * 3);
    for (uint32_t y = 0; y < fb->height; y++) {
        const uint8_t *src = map + fb->offsets[0] + (size_t) y * fb->pitches[0];
        for (uint32_t x = 0; x < fb->width; x++) {
            // XRGB8888 is little-endian: bytes B, G, R, X.
            row[x * 3 + 0] = src[x * 4 + 2];
            row[x * 3 + 1] = src[x * 4 + 1];
            row[x * 3 + 2] = src[x * 4 + 0];
        }
        fwrite(row, 1, (size_t) fb->width * 3, out);
    }
    fclose(out);

    if (dmabuf >= 0) {
        struct dma_buf_sync sync = { .flags = DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ };
        ioctl(dmabuf, DMA_BUF_IOCTL_SYNC, &sync);
    }
    fprintf(stderr, "fb %u: %ux%u %.4s pitch %u\n", fb_id, fb->width, fb->height, (char *) &fb->pixel_format, fb->pitches[0]);
    return 0;
}

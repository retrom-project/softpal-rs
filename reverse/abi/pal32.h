/* Generated from pal32.json; supplements the retained upstream registry. */
#pragma once
#include <stdint.h>
#if defined(_MSC_VER)
#define RETROM_CDECL __cdecl
#else
#define RETROM_CDECL
#endif
typedef int32_t (RETROM_CDECL *PalVideoPlayOneArgument)(const char *filename);
typedef int32_t (RETROM_CDECL *PalCopySpriteToSpriteRGB)(void *destination, int32_t dx, int32_t dy, void *source, int32_t sx, int32_t sy, int32_t width, int32_t height);

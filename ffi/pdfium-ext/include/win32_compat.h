#pragma once

// Windows PDFium artifacts are built with UNICODE, so Win32 GDI aliases such
// as GetCharWidth resolve to GetCharWidthW in both the static library and the
// mirrored headers. Force-include this header before any source on MSVC
// targets so windows.h is processed with the same macros; otherwise the
// extension would declare GetCharWidthA/GetCharWidth and fail to link.
#ifdef _WIN32
#ifndef UNICODE
#define UNICODE
#endif
#ifndef _UNICODE
#define _UNICODE
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif

#include <windows.h>
#endif  // _WIN32

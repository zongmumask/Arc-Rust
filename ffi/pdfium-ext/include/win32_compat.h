#pragma once

// PDFium's public header includes <windows.h>, whose GDI macros rewrite
// C++ method names such as CPDF_TextObject::GetCharWidth into GetCharWidthA.
// Force-include this header before any source on MSVC targets so windows.h is
// already processed and the conflicting macros are gone when PDFium headers
// are parsed. The extension code does not call the Win32 GDI APIs.
#ifdef _WIN32
#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif

#include <windows.h>

#ifdef GetCharWidth
#undef GetCharWidth
#endif
#ifdef GetCharWidthA
#undef GetCharWidthA
#endif
#ifdef GetCharWidthW
#undef GetCharWidthW
#endif
#ifdef DrawText
#undef DrawText
#endif
#ifdef DrawTextA
#undef DrawTextA
#endif
#ifdef DrawTextW
#undef DrawTextW
#endif
#ifdef CreateFont
#undef CreateFont
#endif
#ifdef CreateFontA
#undef CreateFontA
#endif
#ifdef CreateFontW
#undef CreateFontW
#endif
#ifdef GetObject
#undef GetObject
#endif
#ifdef GetObjectA
#undef GetObjectA
#endif
#ifdef GetObjectW
#undef GetObjectW
#endif
#endif  // _WIN32

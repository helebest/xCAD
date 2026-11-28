#ifndef CONFIG_H
#define CONFIG_H 1

#define PACKAGE "libredwg"
#define PACKAGE_NAME "LibreDWG"
#define PACKAGE_TARNAME "libredwg"
#define PACKAGE_VERSION "0.15"
#define PACKAGE_STRING "LibreDWG 0.15"
#define PACKAGE_URL "https://www.gnu.org/software/libredwg/"
#define PACKAGE_BUGREPORT "libredwg@gnu.org"
#define VERSION "0.15"
#define LIBREDWG_SO_VERSION "0:15:0"
#define IS_RELEASE 1

/* Read-only DWG decoder build for WASI sandbox */
#define DISABLE_BINDINGS 1
#define DISABLE_DXF 1
#define DISABLE_JSON 1
#undef USE_WRITE
#undef USE_TRACING

#define STDC_HEADERS 1
#define HAVE_C99 1
#define HAVE_C11 1
#define HAVE__BOOL 1
#define HAVE_CTYPE_H 1
#define HAVE_ENDIAN_H 1
#define HAVE_FLOAT_H 1
#define HAVE_INTTYPES_H 1
#define HAVE_LIMITS_H 1
#define HAVE_STDDEF_H 1
#define HAVE_STDINT_H 1
#define HAVE_STDIO_H 1
#define HAVE_STDLIB_H 1
#define HAVE_STRING_H 1
#define HAVE_STRINGS_H 1
#define HAVE_SYS_STAT_H 1
#define HAVE_SYS_TIME_H 1
#define HAVE_SYS_TYPES_H 1
#define HAVE_UNISTD_H 1
#define HAVE_WCHAR_H 1
#define HAVE_WCTYPE_H 1

#define AX_STRCASECMP_HEADER <strings.h>
#define HAVE_STRCASECMP 1
#define HAVE_STRCASESTR 1
#define HAVE_STRCHR 1
#define HAVE_STRNLEN 1
#define HAVE_STRRCHR 1
#define HAVE_STRSTR 1
#define HAVE_STRTOL 1
#define HAVE_STRTOLL 1
#define HAVE_STRTOUL 1
#define HAVE_STRTOULL 1
#define HAVE_MEMCHR 1
#define HAVE_MEMMEM 1
#define HAVE_MEMMOVE 1
#define HAVE_MALLOC 1
#define HAVE_REALLOC 1
#define HAVE_FLOOR 1
#define HAVE_SQRT 1
#define HAVE_LIBM 1
#define HAVE_WCSCMP 1
#define HAVE_WCSCPY 1
#define HAVE_WCSLEN 1
#define HAVE_WCSNLEN 1
#define HAVE_WCSSTR 1
#define HAVE_GETTIMEOFDAY 1
#define HAVE_GMTIME_R 1
#define HAVE_LE16TOH 1
#define HAVE_LE32TOH 1
#define HAVE_LE64TOH 1
#define HAVE_HTOLE32 1
#define HAVE_HTOLE64 1
#define HAVE_BE64TOH 1
#define HAVE_HTOBE16 1
#define HAVE_HTOBE32 1
#define HAVE_HTOBE64 1

#define HAVE_ATTRIBUTE_VISIBILITY_DEFAULT 1
#define HAVE_FUNC_ATTRIBUTE_ALIGNED 1
#define HAVE_FUNC_ATTRIBUTE_FORMAT 1
#define HAVE_FUNC_ATTRIBUTE_MALLOC 1
#define HAVE_FUNC_ATTRIBUTE_NORETURN 1
#define HAVE_FUNC_ATTRIBUTE_RETURNS_NONNULL 1

#define SIZEOF_SIZE_T 4
#define SIZEOF_WCHAR_T 4
#define PRI_SIZE_T_MODIFIER "z"

#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif

#endif /* CONFIG_H */

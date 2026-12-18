//! Minimal C99 POSIX runtime linked into compiled executables.
//!
//! All exported symbols use bare C names (no leading underscore): `clang`
//! automatically prefixes `_` on macOS Mach-O and leaves bare names on Linux
//! ELF, matching `Target::sym(...)`.

pub const RT_RUNTIME_C: &str = r#"#if !defined(__APPLE__) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

#include <arpa/inet.h>
#include <errno.h>
#include <inttypes.h>
#include <limits.h>
#include <netinet/in.h>
#include <poll.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

/* ============================================================================
 * Internal helpers
 * ============================================================================ */

static int rt_argc = 0;
static char **rt_argv = NULL;

static void rt_write_all_fd(int fd, const uint8_t *buf, size_t len) {
    size_t written = 0;
    while (written < len) {
        ssize_t n = write(fd, buf + written, len - written);
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            break;
        }
        if (n == 0) {
            break;
        }
        written += (size_t)n;
    }
}

static void rt_oom(void) {
    static const uint8_t msg[] = "rattle panic: out of memory\n";
    rt_write_all_fd(2, msg, sizeof(msg) - 1);
    exit(104);
}

static char *rt_make_cstr(
    const uint8_t *ptr,
    uint64_t len,
    char *stack_buf,
    size_t stack_cap
) {
    if (len == 0) {
        stack_buf[0] = '\0';
        return stack_buf;
    }
    if (ptr == NULL || len >= (uint64_t)SIZE_MAX) {
        return NULL;
    }
    if (memchr(ptr, '\0', (size_t)len) != NULL) {
        return NULL;
    }
    char *dst = stack_buf;
    if ((size_t)len >= stack_cap) {
        dst = (char *)malloc((size_t)len + 1);
        if (dst == NULL) {
            return NULL;
        }
    }
    memcpy(dst, ptr, (size_t)len);
    dst[len] = '\0';
    return dst;
}

static void rt_free_cstr(char *cstr, char *stack_buf) {
    if (cstr != NULL && cstr != stack_buf) {
        free(cstr);
    }
}

static const char *rt_getenv_lookup(const uint8_t *kptr, uint64_t klen) {
    if (klen == 0 || kptr == NULL) {
        return NULL;
    }
    char stack_buf[256];
    char *key = rt_make_cstr(kptr, klen, stack_buf, sizeof(stack_buf));
    if (key == NULL) {
        return NULL;
    }
    const char *val = getenv(key);
    rt_free_cstr(key, stack_buf);
    return val;
}

static int rt_parse_ipv4_addr(
    const uint8_t *host,
    uint64_t hlen,
    int64_t port,
    struct sockaddr_in *out_addr
) {
    if (port < 0 || port > 65535 || hlen == 0 || host == NULL) {
        return -1;
    }
    char stack_buf[256];
    char *chost = rt_make_cstr(host, hlen, stack_buf, sizeof(stack_buf));
    if (chost == NULL) {
        return -1;
    }
    memset(out_addr, 0, sizeof(*out_addr));
    out_addr->sin_family = AF_INET;
    out_addr->sin_port = htons((uint16_t)port);
    int ok;
    if (strcmp(chost, "localhost") == 0) {
        ok = inet_pton(AF_INET, "127.0.0.1", &out_addr->sin_addr);
    } else {
        ok = inet_pton(AF_INET, chost, &out_addr->sin_addr);
    }
    rt_free_cstr(chost, stack_buf);
    return (ok == 1) ? 0 : -1;
}

/* ============================================================================
 * Process control (std::process)
 * ============================================================================ */

void __rt_exit(int32_t code) {
    exit(code);
}

/* ============================================================================
 * CLI args & environment
 * ============================================================================ */

void __rt_init_args(int argc, char **argv) {
    if (argc > 0 && argv != NULL) {
        rt_argc = argc;
        rt_argv = argv;
    } else {
        rt_argc = 0;
        rt_argv = NULL;
    }
}

uint64_t __rt_args_count(void) {
    return (uint64_t)rt_argc;
}

const uint8_t *__rt_arg_ptr(uint64_t idx) {
    if (rt_argv == NULL || idx >= (uint64_t)rt_argc || rt_argv[idx] == NULL) {
        return (const uint8_t *)"";
    }
    return (const uint8_t *)rt_argv[idx];
}

uint64_t __rt_arg_len(uint64_t idx) {
    if (rt_argv == NULL || idx >= (uint64_t)rt_argc || rt_argv[idx] == NULL) {
        return 0;
    }
    return (uint64_t)strlen(rt_argv[idx]);
}

int64_t __rt_getenv_found(const uint8_t *kptr, uint64_t klen) {
    return rt_getenv_lookup(kptr, klen) != NULL ? 1 : 0;
}

const uint8_t *__rt_getenv_ptr(const uint8_t *kptr, uint64_t klen) {
    const char *val = rt_getenv_lookup(kptr, klen);
    return val != NULL ? (const uint8_t *)val : (const uint8_t *)"";
}

uint64_t __rt_getenv_len(const uint8_t *kptr, uint64_t klen) {
    const char *val = rt_getenv_lookup(kptr, klen);
    return val != NULL ? (uint64_t)strlen(val) : 0;
}

/* ============================================================================
 * Heap & byte/string helpers
 * ============================================================================ */

void *__rt_alloc(uint64_t bytes) {
    size_t n = (bytes > 0) ? (size_t)bytes : (size_t)1;
    void *p = calloc(1, n);
    if (p == NULL) {
        rt_oom();
        return NULL;
    }
    return p;
}

void *__rt_realloc(void *ptr, uint64_t new_bytes) {
    size_t n = (new_bytes > 0) ? (size_t)new_bytes : (size_t)1;
    void *p = realloc(ptr, n);
    if (p == NULL) {
        rt_oom();
        return NULL;
    }
    return p;
}

void __rt_free(void *ptr) {
    free(ptr);
}

void __rt_memcpy(void *dst, const void *src, uint64_t bytes) {
    if (bytes == 0 || dst == NULL || src == NULL || dst == src) {
        return;
    }
    memmove(dst, src, (size_t)bytes);
}

void __rt_memcpy_at(uint8_t *dst, uint64_t dst_off, const uint8_t *src, uint64_t bytes) {
    if (bytes == 0 || dst == NULL || src == NULL) {
        return;
    }
    if (dst_off > (uint64_t)SIZE_MAX || bytes > (uint64_t)SIZE_MAX - dst_off) {
        exit(104);
    }
    memmove(dst + (size_t)dst_off, src, (size_t)bytes);
}

int64_t __rt_str_eq(
    const uint8_t *a,
    uint64_t alen,
    const uint8_t *b,
    uint64_t blen
) {
    if (alen != blen) {
        return 0;
    }
    if (alen == 0) {
        return 1;
    }
    if (a == b) {
        return 1;
    }
    if (a == NULL || b == NULL) {
        return 0;
    }
    return memcmp(a, b, (size_t)alen) == 0 ? 1 : 0;
}

uint64_t __rt_str_hash(const uint8_t *p, uint64_t len) {
    uint64_t h = UINT64_C(14695981039346656037);
    if (p != NULL) {
        for (uint64_t i = 0; i < len; i++) {
            h ^= (uint64_t)p[i];
            h *= UINT64_C(1099511628211);
        }
    }
    return h;
}

uint64_t __rt_i64_format(int64_t v, uint8_t *buf, uint64_t cap) {
    char tmp[32];
    int n = snprintf(tmp, sizeof(tmp), "%" PRId64, v);
    if (n <= 0 || buf == NULL || cap == 0) {
        return 0;
    }
    uint64_t len = (uint64_t)n;
    uint64_t out_len = (len < cap) ? len : cap;
    memcpy(buf, tmp, (size_t)out_len);
    return out_len;
}

uint64_t __rt_usize_format(uint64_t v, uint8_t *buf, uint64_t cap) {
    char tmp[32];
    int n = snprintf(tmp, sizeof(tmp), "%" PRIu64, v);
    if (n <= 0 || buf == NULL || cap == 0) {
        return 0;
    }
    uint64_t len = (uint64_t)n;
    uint64_t out_len = (len < cap) ? len : cap;
    memcpy(buf, tmp, (size_t)out_len);
    return out_len;
}

/* ============================================================================
 * I/O & floating-point printing
 * ============================================================================ */

void __rt_print_f64(double v, int64_t nl) {
    if (v == 0.0) {
        v = 0.0;
    }
    char buf[64];
    int n = snprintf(buf, sizeof(buf), "%.6g", v);
    if (n < 0) {
        return;
    }
    size_t len = ((size_t)n < sizeof(buf)) ? (size_t)n : (sizeof(buf) - 1);
    if (nl != 0) {
        if (len < sizeof(buf)) {
            buf[len++] = '\n';
            rt_write_all_fd(1, (const uint8_t *)buf, len);
        } else {
            const uint8_t c = '\n';
            rt_write_all_fd(1, (const uint8_t *)buf, len);
            rt_write_all_fd(1, &c, 1);
        }
    } else if (len > 0) {
        rt_write_all_fd(1, (const uint8_t *)buf, len);
    }
}

void __rt_eprint_str(const uint8_t *p, uint64_t len, int64_t nl) {
    if (p != NULL && len > 0) {
        rt_write_all_fd(2, p, (size_t)len);
    }
    if (nl != 0) {
        const uint8_t c = '\n';
        rt_write_all_fd(2, &c, 1);
    }
}

int64_t __rt_stdin_read_line(uint8_t *buf, uint64_t cap) {
    if (cap == 0) {
        return 0;
    }
    if (buf == NULL) {
        return -1;
    }
    uint64_t count = 0;
    int saw_any = 0;
    int got_nl = 0;
    while (count < cap) {
        uint8_t ch = 0;
        ssize_t n = read(0, &ch, 1);
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            return saw_any ? (int64_t)count : -1;
        }
        if (n == 0) {
            break;
        }
        saw_any = 1;
        if (ch == '\n') {
            got_nl = 1;
            break;
        }
        buf[count++] = ch;
    }
    if (!saw_any) {
        return -1;
    }
    if (got_nl && count > 0 && buf[count - 1] == '\r') {
        count--;
    }
    return (int64_t)count;
}

/* ============================================================================
 * Filesystem (std::fs)
 * ============================================================================ */

static int64_t rt_fs_write_mode(
    const uint8_t *path,
    uint64_t plen,
    const uint8_t *data,
    uint64_t dlen,
    const char *mode
) {
    if (plen == 0 || path == NULL) {
        return 0;
    }
    if (dlen > 0 && data == NULL) {
        return 0;
    }
    char stack_buf[512];
    char *cpath = rt_make_cstr(path, plen, stack_buf, sizeof(stack_buf));
    if (cpath == NULL) {
        return 0;
    }
    FILE *f = fopen(cpath, mode);
    rt_free_cstr(cpath, stack_buf);
    if (f == NULL) {
        return 0;
    }
    if (dlen > 0) {
        size_t written = fwrite(data, 1, (size_t)dlen, f);
        if (written != (size_t)dlen) {
            fclose(f);
            return 0;
        }
    }
    if (fflush(f) != 0) {
        fclose(f);
        return 0;
    }
    int fd = fileno(f);
    if (fd < 0 || (fsync(fd) != 0 && errno != EINVAL && errno != ENOTSUP)) {
        fclose(f);
        return 0;
    }
    if (fclose(f) != 0) {
        return 0;
    }
    return 1;
}

int64_t __rt_fs_write(
    const uint8_t *path,
    uint64_t plen,
    const uint8_t *data,
    uint64_t dlen
) {
    return rt_fs_write_mode(path, plen, data, dlen, "wb");
}

int64_t __rt_fs_append(
    const uint8_t *path,
    uint64_t plen,
    const uint8_t *data,
    uint64_t dlen
) {
    return rt_fs_write_mode(path, plen, data, dlen, "ab");
}

uint8_t *__rt_fs_read_alloc(
    const uint8_t *path,
    uint64_t plen,
    uint64_t *out_len
) {
    if (out_len != NULL) {
        *out_len = 0;
    }
    if (plen == 0 || path == NULL) {
        return NULL;
    }
    char stack_buf[512];
    char *cpath = rt_make_cstr(path, plen, stack_buf, sizeof(stack_buf));
    if (cpath == NULL) {
        return NULL;
    }
    FILE *f = fopen(cpath, "rb");
    rt_free_cstr(cpath, stack_buf);
    if (f == NULL) {
        return NULL;
    }

    size_t cap = 4096;
    if (fseek(f, 0, SEEK_END) == 0) {
        long sz = ftell(f);
        if (sz >= 0) {
            if ((uint64_t)sz < (uint64_t)SIZE_MAX) {
                cap = (size_t)sz + 1;
            }
        }
        if (fseek(f, 0, SEEK_SET) != 0) {
            fclose(f);
            return NULL;
        }
    }

    uint8_t *buf = (uint8_t *)malloc(cap);
    if (buf == NULL) {
        fclose(f);
        return NULL;
    }

    size_t len = 0;
    for (;;) {
        if (len == cap) {
            size_t new_cap;
            if (cap < 4096) {
                new_cap = 4096;
            } else if (cap <= SIZE_MAX / 2) {
                new_cap = cap * 2;
            } else {
                free(buf);
                fclose(f);
                return NULL;
            }
            uint8_t *nbuf = (uint8_t *)realloc(buf, new_cap);
            if (nbuf == NULL) {
                free(buf);
                fclose(f);
                return NULL;
            }
            buf = nbuf;
            cap = new_cap;
        }
        size_t n = fread(buf + len, 1, cap - len, f);
        len += n;
        if (n == 0) {
            if (ferror(f)) {
                free(buf);
                fclose(f);
                return NULL;
            }
            break;
        }
    }

    fclose(f);
    if (len == 0) {
        buf[0] = 0;
    }
    if (out_len != NULL) {
        *out_len = (uint64_t)len;
    }
    return buf;
}

int64_t __rt_fs_exists(const uint8_t *path, uint64_t plen) {
    if (plen == 0 || path == NULL) {
        return 0;
    }
    char stack_buf[512];
    char *cpath = rt_make_cstr(path, plen, stack_buf, sizeof(stack_buf));
    if (cpath == NULL) {
        return 0;
    }
    int rc = access(cpath, F_OK);
    rt_free_cstr(cpath, stack_buf);
    return (rc == 0) ? 1 : 0;
}

int64_t __rt_fs_remove(const uint8_t *path, uint64_t plen) {
    if (plen == 0 || path == NULL) {
        return 0;
    }
    char stack_buf[512];
    char *cpath = rt_make_cstr(path, plen, stack_buf, sizeof(stack_buf));
    if (cpath == NULL) {
        return 0;
    }
    int rc = remove(cpath);
    rt_free_cstr(cpath, stack_buf);
    return (rc == 0) ? 1 : 0;
}

int64_t __rt_fs_rename(
    const uint8_t *from,
    uint64_t flen,
    const uint8_t *to,
    uint64_t tlen
) {
    if (flen == 0 || from == NULL || tlen == 0 || to == NULL) {
        return 0;
    }
    char from_stack[512];
    char to_stack[512];
    char *cfrom = rt_make_cstr(from, flen, from_stack, sizeof(from_stack));
    if (cfrom == NULL) {
        return 0;
    }
    char *cto = rt_make_cstr(to, tlen, to_stack, sizeof(to_stack));
    if (cto == NULL) {
        rt_free_cstr(cfrom, from_stack);
        return 0;
    }
    int rc = rename(cfrom, cto);
    rt_free_cstr(cto, to_stack);
    rt_free_cstr(cfrom, from_stack);
    return (rc == 0) ? 1 : 0;
}

/* ============================================================================
 * Networking (std::net, IPv4 TCP POSIX)
 * ============================================================================ */

int64_t __rt_tcp_listen(const uint8_t *host, uint64_t hlen, int64_t port) {
    struct sockaddr_in addr;
    if (rt_parse_ipv4_addr(host, hlen, port, &addr) != 0) {
        return -1;
    }
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) {
        return -1;
    }
    int opt = 1;
    (void)setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &opt, (socklen_t)sizeof(opt));
#ifdef SO_NOSIGPIPE
    (void)setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &opt, (socklen_t)sizeof(opt));
#endif
    if (bind(fd, (struct sockaddr *)&addr, (socklen_t)sizeof(addr)) < 0) {
        close(fd);
        return -1;
    }
    if (listen(fd, 128) < 0) {
        close(fd);
        return -1;
    }
    return (int64_t)fd;
}

int64_t __rt_tcp_local_port(int64_t fd) {
    if (fd < 0 || fd > (int64_t)INT_MAX) {
        return -1;
    }
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    socklen_t alen = (socklen_t)sizeof(addr);
    if (getsockname((int)fd, (struct sockaddr *)&addr, &alen) < 0) {
        return -1;
    }
    if (addr.sin_family != AF_INET) {
        return -1;
    }
    return (int64_t)ntohs(addr.sin_port);
}

int64_t __rt_tcp_accept_timeout(int64_t listener_fd, int64_t timeout_ms) {
    if (listener_fd < 0 || listener_fd > (int64_t)INT_MAX) {
        return -1;
    }
    if (timeout_ms > 0) {
        int wait_ms = (timeout_ms > (int64_t)INT_MAX) ? INT_MAX : (int)timeout_ms;
        struct pollfd pfd;
        pfd.fd = (int)listener_fd;
        pfd.events = POLLIN;
        pfd.revents = 0;
        for (;;) {
            int prc = poll(&pfd, 1, wait_ms);
            if (prc < 0 && errno == EINTR) {
                continue;
            }
            if (prc <= 0) {
                return -1;
            }
            break;
        }
    }
    int cfd;
    for (;;) {
        cfd = accept((int)listener_fd, NULL, NULL);
        if (cfd < 0 && errno == EINTR) {
            continue;
        }
        break;
    }
    if (cfd < 0) {
        return -1;
    }
#ifdef SO_NOSIGPIPE
    {
        int opt = 1;
        (void)setsockopt(cfd, SOL_SOCKET, SO_NOSIGPIPE, &opt, (socklen_t)sizeof(opt));
    }
#endif
    return (int64_t)cfd;
}

int64_t __rt_tcp_accept(int64_t listener_fd) {
    return __rt_tcp_accept_timeout(listener_fd, 0);
}

int64_t __rt_tcp_connect(const uint8_t *host, uint64_t hlen, int64_t port) {
    if (port <= 0 || port > 65535) {
        return -1;
    }
    struct sockaddr_in addr;
    if (rt_parse_ipv4_addr(host, hlen, port, &addr) != 0) {
        return -1;
    }
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) {
        return -1;
    }
#ifdef SO_NOSIGPIPE
    {
        int opt = 1;
        (void)setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &opt, (socklen_t)sizeof(opt));
    }
#endif
    if (connect(fd, (struct sockaddr *)&addr, (socklen_t)sizeof(addr)) < 0) {
        close(fd);
        return -1;
    }
    return (int64_t)fd;
}

int64_t __rt_tcp_write(int64_t fd, const uint8_t *buf, uint64_t len) {
    if (fd < 0 || fd > (int64_t)INT_MAX) {
        return -1;
    }
    if (len == 0) {
        return 0;
    }
    if (buf == NULL) {
        return -1;
    }
    uint64_t written = 0;
    while (written < len) {
        size_t remain = (size_t)(len - written);
#ifdef MSG_NOSIGNAL
        ssize_t n = send((int)fd, buf + written, remain, MSG_NOSIGNAL);
#else
        ssize_t n = write((int)fd, buf + written, remain);
#endif
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            return -1;
        }
        if (n == 0) {
            return -1;
        }
        written += (uint64_t)n;
    }
    return (int64_t)written;
}

int64_t __rt_tcp_read(int64_t fd, uint8_t *buf, uint64_t cap) {
    if (fd < 0 || fd > (int64_t)INT_MAX) {
        return -1;
    }
    if (cap == 0) {
        return 0;
    }
    if (buf == NULL) {
        return -1;
    }
    for (;;) {
        ssize_t n = read((int)fd, buf, (size_t)cap);
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            return -1;
        }
        return (int64_t)n;
    }
}

int64_t __rt_tcp_close(int64_t fd) {
    if (fd < 0 || fd > (int64_t)INT_MAX) {
        return -1;
    }
    return close((int)fd) == 0 ? 0 : -1;
}

int64_t __rt_tcp_set_timeout_ms(int64_t fd, int64_t is_send, int64_t ms) {
    if (fd < 0 || fd > (int64_t)INT_MAX || ms < 0) {
        return 0;
    }
    struct timeval tv;
    tv.tv_sec = (time_t)(ms / 1000);
    tv.tv_usec = (suseconds_t)((ms % 1000) * 1000);
    int opt = is_send ? SO_SNDTIMEO : SO_RCVTIMEO;
    return setsockopt((int)fd, SOL_SOCKET, opt, &tv, (socklen_t)sizeof(tv)) == 0 ? 1 : 0;
}

/* ============================================================================
 * Time (std::time, POSIX monotonic clock & sleep)
 * ============================================================================ */

int64_t __rt_monotonic_ms(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0;
    }
    return (int64_t)ts.tv_sec * INT64_C(1000) + (int64_t)(ts.tv_nsec / 1000000L);
}

void __rt_sleep_ms(int64_t ms) {
    if (ms <= 0) {
        return;
    }
    struct timespec req;
    struct timespec rem;
    req.tv_sec = (time_t)(ms / 1000);
    req.tv_nsec = (long)((ms % 1000) * 1000000LL);
    while (nanosleep(&req, &rem) == -1 && errno == EINTR) {
        req = rem;
    }
}
"#;

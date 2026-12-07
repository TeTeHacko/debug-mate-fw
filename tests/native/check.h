// Mini test framework for host tests (no dependencies).
#pragma once
#include <cstdio>

static int g_failures = 0;
static int g_checks = 0;
#define CHECK(cond, ...)                                                                   \
    do {                                                                                   \
        ++g_checks;                                                                        \
        if (!(cond)) {                                                                     \
            if (++g_failures <= 20) {                                                      \
                std::printf("FAIL %s:%d: %s — ", __FILE__, __LINE__, #cond);               \
                std::printf(__VA_ARGS__);                                                  \
                std::printf("\n");                                                         \
            }                                                                              \
        }                                                                                  \
    } while (0)

static int check_summary()
{
    std::printf("%s: %d checks, %d failures\n", g_failures ? "FAIL" : "OK", g_checks, g_failures);
    return g_failures ? 1 : 0;
}

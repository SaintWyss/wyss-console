/* zig's C runtime refers to these two and does not carry them for Windows. */
long double truncl(long double x) {
    if (!(__builtin_fabsl(x) < 0x1p63L)) return x;
    return __builtin_copysignl((long double)(long long)x, x);
}
long double roundl(long double x) {
    long double t = truncl(x);
    return __builtin_fabsl(x - t) >= 0.5L ? t + __builtin_copysignl(1.0L, x) : t;
}

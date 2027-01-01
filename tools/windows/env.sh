# Leaves a bash ready to build for Windows from Linux. Use: source tools/windows/env.sh
#   WYSS_ZIG            zig 0.17.0
#   WYSS_WIN_SYSROOT    folder with the packages of MSYS2 unpacked (it holds clang64/)
#   WYSS_WIN_GHOSTTY    ghostty-vt.dll, with its lib/ghostty-vt.lib beside bin/
# docs/WINDOWS.md says where each comes from.
: "${WYSS_ZIG:?zig 0.17.0}" "${WYSS_WIN_SYSROOT:?folder that holds clang64}" "${WYSS_WIN_GHOSTTY:?ghostty-vt.dll}"
_here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
_work=${WYSS_TEST_SCRATCH:-$HOME/.cache/wyss-build}/windows-tools
mkdir -p -- "$_work/lib"
# zig looks for x.lib where MSYS2 has libx.dll.a. Not for libunwind: zig carries its own, and
# wyss-screen may load nothing else from its folder.
for _l in "$WYSS_WIN_SYSROOT"/clang64/lib/lib*.dll.a; do
    _n=${_l##*/lib}
    [[ $_n != unwind.dll.a ]] || continue
    ln -sfn -- "$_l" "$_work/lib/${_n%.dll.a}.lib"
done
ln -sfn -- "$(dirname -- "$(dirname -- "$WYSS_WIN_GHOSTTY")")/lib/ghostty-vt.lib" "$_work/lib/ghostty-vt.lib"
# The one import library of Windows that rustc asks for and zig has under another name.
"$WYSS_ZIG" dlltool -m i386:x86-64 -l "$_work/lib/synchronization.lib" \
    -d "$("$WYSS_ZIG" env | sed -nE 's/^ *"?\.?lib_dir"? *[=:] *"(.*)",?/\1/p')/libc/mingw/lib-common/api-ms-win-core-synch-l1-2-0.def"
"$WYSS_ZIG" cc -target x86_64-windows-gnu -O2 -c "$_here/longdouble.c" -o "$_work/longdouble.o"
cat > "$_work/cc" <<EOF
#!/bin/bash
a=(); for x in "\$@"; do case \$x in --target=*) ;; *) a+=("\$x");; esac; done
# The checks zig adds to C without optimization need libraries it does not have for Windows.
exec "$WYSS_ZIG" cc -target x86_64-windows-gnu "\${a[@]}" -fno-sanitize=undefined -fno-stack-protector
EOF
cat > "$_work/ar" <<EOF
#!/bin/bash
exec "$WYSS_ZIG" ar "\$@"
EOF
# zig brings its own C runtime and finds libraries by itself: these options of rustc are in the way.
# (rustc guesses the kind of linker from the name of the file: "ld" would be the wrong one.)
cat > "$_work/linker" <<EOF
#!/bin/bash
a=()
for x in "\$@"; do case \$x in
    -Wl,-Bdynamic|-Wl,-Bstatic|-lmsvcrt|-L*/clang64/lib) ;;
    -Wl,*.def) a+=("\${x#-Wl,}");; # zig takes the list of exports as one more file
    @*) sed -i -E '/-Wl,-B(dynamic|static)|-lmsvcrt|clang64\/lib"?\$/d' "\${x#@}"; a+=("\$x");;
    *) a+=("\$x");;
esac; done
exec "$WYSS_ZIG" cc -target x86_64-windows-gnu "\${a[@]}" "$_work/longdouble.o"
EOF
chmod 755 -- "$_work/cc" "$_work/ar" "$_work/linker"
export LC_ALL=C PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_PATH= PKG_CONFIG_SYSROOT_DIR="$WYSS_WIN_SYSROOT"
export PKG_CONFIG_LIBDIR="$WYSS_WIN_SYSROOT/clang64/lib/pkgconfig"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER="$_work/linker"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_RUSTFLAGS="-L native=$_work/lib"
export CC_x86_64_pc_windows_gnullvm="$_work/cc" AR_x86_64_pc_windows_gnullvm="$_work/ar"
export WYSS_WIN_RC="$WYSS_ZIG rc" WYSS_WIN_SYSROOT WYSS_WIN_GHOSTTY
unset _here _l _n _work

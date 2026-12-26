#!/usr/bin/env bash
# Makes a static library that stands in for a shared one, and loads the real
# one when the program starts, if it is there.
#
#   packaging/linux/optional.sh <link name> <soname> <output folder>
#
# A program linked to a shared library does not start without it. An X11
# desktop may have no PipeWire, and a machine without a GPU no libva; neither
# keeps Scythe from recording there. Calling a function of a missing library
# ends the program, so ask platform::library first.
set -euo pipefail
NAME=$1 SONAME=$2 OUT=$3
FILE=$(ldconfig -p | awk -v so="$SONAME" '$1 == so && /x86-64/ {print $NF; exit}')
[ -n "$FILE" ] || { echo "$SONAME is not installed" >&2; exit 1; }
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

nm -D --defined-only "$FILE" | awk '$2 ~ /^[TW]$/ {sub(/@.*/, "", $3); print $3}' | grep -v '^_' | sort -u > "$WORK/functions"
{
    echo '#define _GNU_SOURCE'
    echo '#include <dlfcn.h>'
    echo '#include <stdio.h>'
    echo '#include <stdlib.h>'
    echo "#define COUNT $(wc -l < "$WORK/functions")"
    echo '__attribute__((used)) static void *slots[COUNT];'
    echo 'static const char *const names[COUNT] = {'
    sed 's/.*/"&",/' "$WORK/functions"
    echo '};'
    echo "static void missing(void) { fputs(\"$SONAME is not installed\\n\", stderr); abort(); }"
    echo '__attribute__((constructor)) static void load(void) {'
    echo "    void *library = dlopen(\"$SONAME\", RTLD_NOW | RTLD_LOCAL);"
    echo '    for (int i = 0; i < COUNT; i++) {'
    echo '        slots[i] = library ? dlsym(library, names[i]) : 0;'
    echo '        if (!slots[i]) slots[i] = (void *)missing;'
    echo '    }'
    echo '}'
    echo '__asm__(".text\n"'
    awk '{printf "\".globl %s\\n.type %s, @function\\n%s: endbr64\\njmp *slots+%d(%%rip)\\n.size %s, . - %s\\n\"\n", $1, $1, $1, (NR - 1) * 8, $1, $1}' "$WORK/functions"
    echo ');'
} > "$WORK/stub.c"
gcc -O2 -fPIC -fno-lto -c "$WORK/stub.c" -o "$WORK/stub.o"
mkdir -p "$OUT"
rm -f "$OUT/lib$NAME.a"
ar rcs "$OUT/lib$NAME.a" "$WORK/stub.o"
echo "$SONAME: $(wc -l < "$WORK/functions") functions"

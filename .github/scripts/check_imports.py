"""Fail when a Windows program needs Microsoft's Visual C++ runtime.

usage: check_imports.py PROGRAM.exe...

A program that imports the C runtime from a DLL does not start on a PC where
that runtime is not installed. The released programs hold it themselves
(`-C target-feature=+crt-static`), and this check reads the import tables of
the built files to see that it stayed so. It reads the files only; it runs
nothing and needs no package.

Exit code: 0 when no program imports such a runtime, 1 when one does, 2 when a
file cannot be read as a Windows program or imports nothing at all (2 also
when both happen).
"""

import struct
import sys

# Names that begin like this belong to a C or C++ runtime that the released
# programs are built to hold themselves. Most of them have to be installed
# (vcruntime140.dll, msvcp140.dll, msvcr120.dll and their like, and the
# runtimes of other compilers). A few come with Windows 10 and 11
# (ucrtbase.dll, the api-ms-win-crt- set) and are refused all the same, because
# a program built with the static runtime imports none of them. msvcrt.dll is
# allowed: it is part of every Windows.
FORBIDDEN = (
    "vcruntime",
    "msvcp",
    "msvcr",
    "msvcm",
    "ucrtbase",
    "api-ms-win-crt-",
    "concrt",
    "vcomp",
    "vcamp",
    "vccorlib",
    "mfc1",
    "atl1",
    "libomp",
    "clang_rt",
    "libgcc",
    "libstdc++",
    "libwinpthread",
)
ALLOWED = ("msvcrt.dll",)


def is_forbidden(name):
    low = name.lower()
    return low.startswith(FORBIDDEN) and low not in ALLOWED


# Entries of the data directory in the optional header.
IMPORTS = 1
DELAYED_IMPORTS = 13


class NotAProgram(Exception):
    pass


def unpack(fmt, data, offset):
    try:
        return struct.unpack_from("<" + fmt, data, offset)
    except struct.error:
        raise NotAProgram("the file ends too early") from None


def imported_libraries(data):
    """The names of the libraries a PE file imports, delay-loaded ones too."""
    if data[:2] != b"MZ":
        raise NotAProgram("no MZ header")
    (pe,) = unpack("I", data, 0x3C)
    if data[pe:pe + 4] != b"PE\0\0":
        raise NotAProgram("no PE header")
    (section_count,) = unpack("H", data, pe + 6)
    (optional_size,) = unpack("H", data, pe + 20)
    optional = pe + 24
    (magic,) = unpack("H", data, optional)
    if magic == 0x20B:  # 64-bit
        (image_base,) = unpack("Q", data, optional + 24)
        directories = optional + 112
    elif magic == 0x10B:  # 32-bit
        (image_base,) = unpack("I", data, optional + 28)
        directories = optional + 96
    else:
        raise NotAProgram("unknown optional header 0x%x" % magic)
    (directory_count,) = unpack("I", data, directories - 4)

    sections = []
    for i in range(section_count):
        at = optional + optional_size + 40 * i
        virtual_size, address, raw_size, raw = unpack("4I", data, at + 8)
        sections.append((address, max(virtual_size, raw_size), raw, raw_size))

    def offset_of(address):
        for start, size, raw, raw_size in sections:
            if start <= address < start + size and address - start < raw_size:
                return raw + address - start
        raise NotAProgram("address 0x%x is in no section" % address)

    def name_at(address):
        start = offset_of(address)
        end = data.find(b"\0", start)
        if end < 0:
            raise NotAProgram("a library name does not end")
        return data[start:end].decode("ascii", "replace")

    def table(index):
        if index >= directory_count:
            return None
        address, size = unpack("2I", data, directories + 8 * index)
        return offset_of(address) if address and size else None

    names = []
    at = table(IMPORTS)
    while at is not None:
        entry = unpack("5I", data, at)
        if not any(entry):
            break
        names.append(name_at(entry[3]))
        at += 20
    if not names:
        # Every real program imports something, so this is no pass.
        raise NotAProgram("it has no import table, or an empty one")
    at = table(DELAYED_IMPORTS)
    while at is not None:
        entry = unpack("8I", data, at)
        if not any(entry):
            break
        # Bit 0 says that the entry holds addresses relative to the image.
        names.append(name_at(entry[1] if entry[0] & 1 else entry[1] - image_base))
        at += 32
    return names


def main(paths):
    if not paths:
        print("usage: check_imports.py PROGRAM.exe...", file=sys.stderr)
        return 2
    code = 0
    for path in paths:
        try:
            with open(path, "rb") as handle:
                names = imported_libraries(handle.read())
        except (OSError, NotAProgram) as e:
            print("%s: cannot read the import table: %s" % (path, e))
            code = 2
            continue
        bad = sorted({n for n in names if is_forbidden(n)}, key=str.lower)
        if bad:
            print("%s: FAILED, imports the C runtime: %s" % (path, ", ".join(bad)))
            code = max(code, 1)
        else:
            print("%s: ok, %d imported libraries, none of them the C runtime" % (path, len(names)))
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

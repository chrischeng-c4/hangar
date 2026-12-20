"""Ends every process that works in a trial folder, also one that left its
parent: `sweep.py <folder>`. A process is chosen by its working folder, so
this is safe with and without the sandbox."""

import ctypes
import os
import signal
import sys

LIBPROC = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
# PROC_PIDVNODEPATHINFO: the path of the working folder follows the 152 bytes
# of its vnode_info; the whole struct has 2352 bytes.
VNODE_PATHS, PATH_AT, SIZE = 9, 152, 2352


def working_folder(pid):
    data = ctypes.create_string_buffer(SIZE)
    if LIBPROC.proc_pidinfo(pid, VNODE_PATHS, ctypes.c_uint64(0), data,
                            SIZE) != SIZE:
        return None
    return os.fsdecode(data.raw[PATH_AT:PATH_AT + 1024].split(b"\0")[0])


def pids():
    found = (ctypes.c_int * 8192)()
    count = LIBPROC.proc_listallpids(found, ctypes.sizeof(found))
    return [pid for pid in found[:max(count, 0)] if pid > 1]


def with_ancestors(pid):
    """`pid` and the processes it comes from: never ended."""
    found = {pid}
    while pid > 1:
        data = ctypes.create_string_buffer(256)
        # PROC_PIDTBSDINFO; the parent is the fifth 32-bit field.
        if LIBPROC.proc_pidinfo(pid, 3, ctypes.c_uint64(0), data, 136) != 136:
            break
        pid = int.from_bytes(data.raw[16:20], "little")
        found.add(pid)
    return found


def trial_folder(folder):
    """`folder` as a real path, when it is below a temporary folder."""
    real = os.path.realpath(folder)
    for root in ("/private/tmp/", "/private/var/folders/"):
        if real.startswith(root):
            return real
    sys.exit(f"sweep: {folder} is not below a temporary folder")


def sweep(folder):
    root = trial_folder(folder)
    ended, spared = [], with_ancestors(os.getpid())
    # A second round finds what was started while the first one ran.
    for _ in range(2):
        for pid in pids():
            if pid in spared:
                continue
            cwd = working_folder(pid)
            if cwd and (cwd == root or cwd.startswith(root + os.sep)):
                try:
                    os.kill(pid, signal.SIGKILL)
                    ended.append(pid)
                except (ProcessLookupError, PermissionError):
                    pass
    return ended


if __name__ == "__main__":
    sweep(sys.argv[1])

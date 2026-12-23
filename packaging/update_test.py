"""Lets a copy of the app that thinks it is old update itself from GitHub, on a hidden desktop of its own.

update_test.py <DataUsage.exe built with an old version number>
Two copies run: one updates normally; the other has its download changed before the click and must refuse it.
"""
import ctypes as C, hashlib, os, shutil, sys, tempfile, threading, time
from ctypes import wintypes as W

u, k = C.WinDLL("user32", use_last_error=True), C.WinDLL("kernel32", use_last_error=True)
u.CreateDesktopW.restype = W.HANDLE
u.CreateDesktopW.argtypes = [W.LPCWSTR, W.LPCWSTR, C.c_void_p, W.DWORD, W.DWORD, C.c_void_p]
u.SetThreadDesktop.argtypes = [W.HANDLE]
u.FindWindowW.restype = W.HWND
u.FindWindowW.argtypes = [W.LPCWSTR, W.LPCWSTR]
u.PostMessageW.argtypes = [W.HWND, W.UINT, W.WPARAM, W.LPARAM]
u.GetClientRect.argtypes = [W.HWND, C.POINTER(W.RECT)]
u.GetDpiForWindow.argtypes = [W.HWND]
u.GetWindowThreadProcessId.argtypes = [W.HWND, C.POINTER(W.DWORD)]
k.OpenProcess.restype = W.HANDLE
k.QueryFullProcessImageNameW.argtypes = [W.HANDLE, W.DWORD, W.LPWSTR, C.POINTER(W.DWORD)]
k.TerminateProcess.argtypes = [W.HANDLE, W.UINT]
k.CloseHandle.argtypes = [W.HANDLE]
u.SetProcessDpiAwarenessContext.argtypes = [C.c_void_p]
u.SetProcessDpiAwarenessContext(C.c_void_p(-4))

def sha(p): return hashlib.sha256(open(p, "rb").read()).hexdigest()
def until(what, seconds, f):
    end = time.time() + seconds
    while time.time() < end:
        try:
            r = f()
        except OSError:
            r = None
        if r: return r
        time.sleep(0.25)
    raise AssertionError("gave up waiting: " + what)
def pid(h):
    p = W.DWORD(); u.GetWindowThreadProcessId(h, C.byref(p)); return p.value
def image(p):
    h = k.OpenProcess(0x1000, False, p); b = C.create_unicode_buffer(1024); n = W.DWORD(1024)
    k.QueryFullProcessImageNameW(h, 0, b, C.byref(n)); k.CloseHandle(h); return b.value
def end(p):
    h = k.OpenProcess(1, False, p); k.TerminateProcess(h, 0); k.CloseHandle(h)

def click(h):
    """The update button is the top one above "Refresh". It sits higher when the message under it takes more lines."""
    r = W.RECT(); u.GetClientRect(h, C.byref(r)); s = u.GetDpiForWindow(h) / 96
    for up in range(117, 200, 20):
        at = (int(r.bottom - up * s) << 16) | int(120 * s)
        for m, w in ((0x200, 0), (0x201, 1), (0x202, 0)): u.PostMessageW(h, m, w, at)

def trial(name, exe, spoil):
    folder = tempfile.mkdtemp(prefix="update_"); app = os.path.join(folder, "DataUsage.exe")
    new, old = os.path.join(folder, "DataUsage.new"), os.path.join(folder, "DataUsage.old")
    shutil.copy(exe, app); first = sha(app)
    open(new, "wb").write(b"half a download"); open(old, "wb").write(b"the version before")
    desk = f"update_{name}_{os.getpid()}"
    d = u.CreateDesktopW(desk, None, None, 0, 0x10000000, None)
    assert d and u.SetThreadDesktop(d), C.get_last_error()
    pids = set()
    try:
        # subprocess can't name a desktop, so the start is done by hand.
        class SI(C.Structure):
            _fields_ = [("cb", W.DWORD), ("r", W.LPWSTR), ("desktop", W.LPWSTR), ("title", W.LPWSTR)] + [(f"n{i}", W.DWORD) for i in range(8)] + [("a", W.WORD), ("b", W.WORD), ("c", C.c_void_p), ("i", W.HANDLE), ("o", W.HANDLE), ("e", W.HANDLE)]
        class PI(C.Structure): _fields_ = [("p", W.HANDLE), ("t", W.HANDLE), ("pid", W.DWORD), ("tid", W.DWORD)]
        s, p = SI(cb=C.sizeof(SI), desktop=desk), PI()
        assert k.CreateProcessW(app, None, None, None, False, 0, None, folder, C.byref(s), C.byref(p)), C.get_last_error()
        pids.add(p.pid)
        h = until("window", 20, lambda: u.FindWindowW("DataUsageWindow", None))
        until("old file deleted", 15, lambda: not os.path.exists(old))
        until("download", 60, lambda: os.path.getsize(new) > 100_000)
        time.sleep(1); got = sha(new); assert got != first
        # Reading older history moves the button, so it is tried until something happens.
        if spoil:
            time.sleep(2); open(new, "ab").write(b"x")
            for _ in range(20): click(h); time.sleep(1)
            assert sha(app) == first and pid(h) == p.pid and not os.path.exists(old), "a changed download was used"
        else:
            # A program file that is being read can't be replaced: the app has to say so and let the person try again.
            with open(app, "rb"): click(h); time.sleep(2)
            assert sha(app) == first and sha(new) == got and pid(h) == p.pid and not os.path.exists(old), "a failed update changed something"
            def updated():
                # The program itself is only read once the download is gone, or this would get in the way of replacing it.
                if not os.path.exists(new): return sha(app) == got
                if u.FindWindowW("DataUsageWindow", None) == h: click(h)
            until("new file in place", 120, updated)
            h2 = until("new window", 20, lambda: (lambda x: x and pid(x) != p.pid and x)(u.FindWindowW("DataUsageWindow", None)))
            pids.add(pid(h2))
            assert os.path.samefile(image(pid(h2)), app), image(pid(h2))
            assert not os.path.exists(new)
            # Versions from 2.5.0 on delete the replaced file when they start.
            until("replaced file deleted", 15, lambda: not os.path.exists(old))
            time.sleep(3); assert u.FindWindowW("DataUsageWindow", None) == h2, "the new version didn't stay open"
        print(name, "ok", got[:12], flush=True)
        return True
    finally:
        for x in pids: end(x)
        time.sleep(1); shutil.rmtree(folder, ignore_errors=True)

if __name__ == "__main__":
    good = []
    ts = [threading.Thread(target=lambda n=n, s=s: good.append(trial(n, sys.argv[1], s))) for n, s in (("update", False), ("spoiled", True))]
    for t in ts: t.start()
    for t in ts: t.join()
    sys.exit(0 if len(good) == 2 else 1)

"""NVIDIA's shader heap for the game, through the driver's own per-program profiles.

The driver keeps the compiled code of every pipeline in a heap of 512 MiB unless a program's profile says otherwise.
Other projects running this title trace most of their "device removed" crashes (0x887A0005) on NVIDIA cards to it
filling up. This reads the size the driver uses for leonida.exe, sets 1024 or 2048 MiB, or takes the setting away.

    python bta_nvheap.py             what is set now (changes nothing)
    python bta_nvheap.py 2048        set it (Windows asks for administrator rights; 1024 for cards with 8 GB or less)
    python bta_nvheap.py remove      back to the driver's own size

Only the profile of leonida.exe is touched: no other program, no file of the game. Start the game again afterwards.

The setting's number, NvAPI's call ids and the structures are from larp's `nvprofile.rs` (larpcity/larp at fa29b64ed),
which ported them from Darner; GPL-3.0-or-later.
"""
import ctypes as C
import os
import subprocess
import sys

SETTING = 0x001ABC0F          # the shader heap's size in bytes
EXE = "leonida.exe"
PROFILE = "BTA (shader heap)"
SIZES = (1024, 2048)
DEFAULT_MB = 512
OK, SETTING_NOT_FOUND, PROFILE_NOT_FOUND, EXE_NOT_FOUND, NO_RIGHTS = 0, -160, -163, -166, -137

Text = C.c_wchar * 2048
Ptr = C.c_void_p
U32 = C.c_uint32


class _Profile(C.Structure):
    _fields_ = [("version", U32), ("name", Text), ("gpu", U32), ("predefined", U32), ("apps", U32), ("settings", U32)]


class _App(C.Structure):
    _fields_ = [("version", U32), ("predefined", U32), ("name", Text), ("friendly", Text), ("launcher", Text)]


class _Setting(C.Structure):
    _fields_ = [("version", U32), ("name", Text), ("id", U32), ("kind", U32), ("location", U32),
                ("is_predefined", U32), ("predefined_valid", U32), ("predefined", C.c_ubyte * 4100), ("current", C.c_ubyte * 4100)]


class HeapError(Exception):
    pass


class NeedsAdmin(HeapError):
    pass


_CALLS = {  # name: (id, argument types)
    "Initialize": (0x0150E828, ()),
    "DRS_CreateSession": (0x0694D52E, (C.POINTER(Ptr),)),
    "DRS_DestroySession": (0xDAD9CFF8, (Ptr,)),
    "DRS_LoadSettings": (0x375DBD6B, (Ptr,)),
    "DRS_SaveSettings": (0xFCBC7E14, (Ptr,)),
    "DRS_FindProfileByName": (0x7E4A9A0B, (Ptr, C.POINTER(Text), C.POINTER(Ptr))),
    "DRS_CreateProfile": (0xCC176068, (Ptr, C.POINTER(_Profile), C.POINTER(Ptr))),
    "DRS_DeleteProfile": (0x17093206, (Ptr, Ptr)),
    "DRS_GetProfileInfo": (0x61CD6FD6, (Ptr, Ptr, C.POINTER(_Profile))),
    "DRS_CreateApplication": (0x4347A9DE, (Ptr, Ptr, C.POINTER(_App))),
    "DRS_FindApplicationByName": (0xEEE566B2, (Ptr, C.POINTER(Text), C.POINTER(Ptr), C.POINTER(_App))),
    "DRS_GetSetting": (0x73BF8338, (Ptr, Ptr, U32, C.POINTER(_Setting))),
    "DRS_SetSetting": (0x577DD202, (Ptr, Ptr, C.POINTER(_Setting))),
    "DRS_DeleteProfileSetting": (0xE4A26362, (Ptr, Ptr, U32)),
}


def _new(kind):
    s = kind()
    s.version = C.sizeof(kind) | 1 << 16
    return s


class _Driver:
    """The driver's settings, loaded once; a context manager."""

    def __enter__(self):
        try:  # System32 only (LOAD_LIBRARY_SEARCH_SYSTEM32)
            query = C.WinDLL("nvapi64.dll", winmode=0x800).nvapi_QueryInterface
        except (OSError, AttributeError):
            raise HeapError("no NVIDIA driver on this PC")
        query.restype, query.argtypes = Ptr, [U32]
        self._query, self.session = query, Ptr()
        self.call("Initialize")
        self.call("DRS_CreateSession", C.byref(self.session))
        try:
            self.call("DRS_LoadSettings", self.session)
        except HeapError:
            self.__exit__()
            raise
        return self

    def __exit__(self, *_):
        self.call("DRS_DestroySession", self.session, allow=None)

    def call(self, name, *args, allow=()):
        """Calls NvAPI; a status other than 0 raises unless it is in `allow` (None: any)."""
        ident, types = _CALLS[name]
        address = self._query(ident)
        if not address:
            raise HeapError("this NVIDIA driver has no NvAPI_" + name)
        status = C.CFUNCTYPE(C.c_int, *types)(address)(*args)
        if status == NO_RIGHTS:
            raise NeedsAdmin("the driver wants administrator rights for this change")
        if status != OK and allow is not None and status not in allow:
            raise HeapError("NvAPI_%s failed (%d)" % (name, status))
        return status

    def app_profile(self):
        """(profile, its name) the driver uses for leonida.exe, or None."""
        handle, key = Ptr(), Text()
        key.value = EXE
        if self.call("DRS_FindApplicationByName", self.session, C.byref(key), C.byref(handle), C.byref(_new(_App)),
                     allow=(EXE_NOT_FOUND,)) != OK:
            return None
        info = _new(_Profile)
        self.call("DRS_GetProfileInfo", self.session, handle, C.byref(info))
        return handle, info.name

    def size(self, handle):
        s = _new(_Setting)
        if self.call("DRS_GetSetting", self.session, handle, SETTING, C.byref(s), allow=(SETTING_NOT_FOUND,)) != OK:
            return None
        return int.from_bytes(bytes(s.current[:4]), "little") >> 20


def current():
    """The size set for the game in MiB, or None for the driver's own. HeapError without an NVIDIA driver."""
    with _Driver() as d:
        found = d.app_profile()
        return d.size(found[0]) if found else None


def set_size(mb):
    """Sets the size. A profile that already holds leonida.exe keeps everything else in it."""
    if mb not in SIZES:
        raise HeapError("use %s" % " or ".join(map(str, SIZES)))
    with _Driver() as d:
        found = d.app_profile()
        handle = found[0] if found else Ptr()
        if not found:
            name = Text()
            name.value = PROFILE
            if d.call("DRS_FindProfileByName", d.session, C.byref(name), C.byref(handle), allow=(PROFILE_NOT_FOUND,)) != OK:
                profile = _new(_Profile)
                profile.name = PROFILE
                d.call("DRS_CreateProfile", d.session, C.byref(profile), C.byref(handle))
            app = _new(_App)
            app.name = app.friendly = EXE
            d.call("DRS_CreateApplication", d.session, handle, C.byref(app))
        s = _new(_Setting)
        s.id, s.kind = SETTING, 0  # a DWORD
        C.memmove(s.current, (mb << 20).to_bytes(4, "little"), 4)
        d.call("DRS_SetSetting", d.session, handle, C.byref(s))
        d.call("DRS_SaveSettings", d.session)


def remove():
    """Takes the setting away: our own profile whole, in anybody else's only this one value."""
    with _Driver() as d:
        found = d.app_profile()
        if not found or d.size(found[0]) is None:
            return False
        if found[1] == PROFILE:
            d.call("DRS_DeleteProfile", d.session, found[0])
        else:
            d.call("DRS_DeleteProfileSetting", d.session, found[0], SETTING)
        d.call("DRS_SaveSettings", d.session)
        return True


def is_admin():
    return bool(C.windll.shell32.IsUserAnAdmin())


def set_as_admin(what):
    """Runs this file with `what` behind Windows' own administrator prompt and waits. True when it worked."""
    quote = lambda s: "'" + s.replace("'", "''") + "'"
    script = ("$p = Start-Process -FilePath %s -ArgumentList %s -Verb RunAs -Wait -PassThru; exit $p.ExitCode"
              % (quote(sys.executable), quote('"%s" %s' % (os.path.abspath(__file__), what))))
    return subprocess.call(["powershell", "-NoProfile", "-Command", script], stderr=subprocess.DEVNULL) == 0


def describe(mb):
    return "%d MB" % mb if mb else "the driver's own %d MB" % DEFAULT_MB


def main(argv):
    try:
        if not argv:
            print("shader heap for %s: %s" % (EXE, describe(current())))
            return 0
        if argv != ["remove"] and argv not in [[str(s)] for s in SIZES]:
            print(__doc__)
            return 2
        if not is_admin():
            if not set_as_admin(argv[0]):
                print("not changed: the administrator prompt was refused, or the driver did not take it")
                return 1
        elif argv == ["remove"]:
            remove()
        else:
            set_size(int(argv[0]))
        print("shader heap for %s: %s. Start the game again for it to apply." % (EXE, describe(current())))
        return 0
    except HeapError as e:
        print("not changed: %s" % e if argv else str(e))
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

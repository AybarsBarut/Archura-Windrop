# SPDX-License-Identifier: GPL-2.0-only
"""Write a separate Windows 11 x64 register-proxy INF for offline WDK checks."""
import argparse
from contextlib import contextmanager, suppress
from os import fstat
from os.path import samestat
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
INF = ROOT / "driver/regproxy/winawdl_regproxy.inf"
OLD = "NTamd64.10.0...19041"
NEW = "NTamd64.10.0.1..22000"  # VER_NT_WORKSTATION, first Windows 11 build


def render(source):
    """Apply just the reviewed changes. Keep the desktop class and board list."""
    lines = source.splitlines()

    def unique(line):
        matches = [s for s in lines if s.partition(";")[0].strip().lower() == line.lower()]
        if matches != [line]:
            raise ValueError(f"Expected exactly one {line}")
        return lines.index(line)

    maker = unique("[Manufacturer]")
    models = unique(f"[Models.{OLD}]")
    service = unique("[RegProxy.NT.Services]")
    wdf = unique("[RegProxy.NT.Wdf]")
    if not maker < models < service < wdf:
        raise ValueError("Unexpected INF section order")
    if lines[maker + 1:models] != [f"%Provider% = Models, {OLD}", ""]:
        raise ValueError("Review the manufacturer targets before changing them")
    if sum(line.strip().lower().startswith("[models") for line in lines) != 1:
        raise ValueError("Unexpected additional model section")

    # Do not silently drop new service directives when the desktop INF changes.
    current = [line for line in lines[service + 1:wdf] if line and not line.startswith(";")]
    if current != [
        "AddService = WUDFRd, 0x000001fa, WUDFRD_ServiceInstall",
        "[WUDFRD_ServiceInstall]",
        "DisplayName   = %WudfRdDisplayName%",
        "ServiceType   = 1",
        "StartType     = 3",
        "ErrorControl  = 1",
        r"ServiceBinary = %12%\WUDFRd.sys",
    ]:
        raise ValueError("Review the desktop WUDFRd service registration")

    if source.lower().count("%wudfrddisplayname%") != 1:
        raise ValueError("Review uses of the WUDFRd display name")

    lines[maker + 1] = f"%Provider% = Models, {NEW}"
    lines[models] = f"[Models.{NEW}]"
    lines[service + 1:wdf] = ["Include = WUDFRD.inf", "Needs = WUDFRD.NT.Services", ""]
    lines.pop(unique('WudfRdDisplayName = "Windows Driver Foundation - User-mode Driver Framework Reflector"'))
    return "\n".join(lines) + "\n"


@contextmanager
def file_step(stage):
    """Keep the operation and errno without exposing paths in diagnostics."""
    try:
        yield
    except OSError as error:
        raise OSError(error.errno, stage) from None


def write_fixture(directory):
    # A case-insensitive filesystem can spell the same parent several ways.
    with file_step("Check output directory"):
        try:
            parent = directory.parent.resolve(strict=True)
            # Resolve the parent once. Leave the final component for exclusive mkdir,
            # so an existing link (including a dangling one) is never followed.
            destination = parent / directory.name
            # A Windows leaf such as D:offline can change drives when joined.
            if destination.parent != parent or destination.name != directory.name:
                raise ValueError("Invalid output directory name")
        except RuntimeError:  # Older pathlib versions include the path in symlink-loop errors.
            raise ValueError("Cannot resolve output directory") from None
        if destination == ROOT or any(p.samefile(ROOT) for p in (parent, *parent.parents)):
            raise ValueError("Choose a new directory outside the checkout")
    with file_step("Read source INF"):
        data = INF.read_bytes()
    try:
        source = data.decode("ascii")
    except UnicodeDecodeError:
        raise ValueError(f"{INF.name} contains non-ASCII bytes") from None
    data = render(source).encode("ascii")
    target = destination / INF.name
    with file_step("Create output directory"):
        destination.mkdir()
    with file_step("Write test INF"):
        created = None
        try:
            with target.open("xb") as out:
                try:
                    created = fstat(out.fileno())
                except BaseException:
                    # Retry only for rollback, while the original handle is still open.
                    # If identity stays unknown, never guess from the pathname.
                    with suppress(OSError):
                        created = fstat(out.fileno())
                    raise
                out.write(data)
        except BaseException:
            # Propagate interruptions too. Never remove a pre-existing file or a non-empty directory.
            with suppress(OSError):
                if created is not None and samestat(created, target.lstat()):
                    target.unlink()
            with suppress(OSError):
                destination.rmdir()
            raise
    return target


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="New directory outside the checkout")
    args = parser.parse_args()
    try:
        print(write_fixture(args.directory))
    except (OSError, ValueError) as error:
        parser.error(str(error))

"""Package a Linux executable on Windows with explicit Unix permissions."""

import gzip
import sys
import tarfile
from pathlib import Path
from tempfile import TemporaryDirectory


def packageLinux(source, output):
    entry = tarfile.TarInfo("sqlitilite")
    entry.size = source.stat().st_size
    entry.mode = 0o755
    with TemporaryDirectory(dir=output.parent) as temp:
        archive = Path(temp) / output.name
        with archive.open("wb") as raw, gzip.GzipFile(
            filename="", mode="wb", fileobj=raw, mtime=0
        ) as compressed:
            with tarfile.open(fileobj=compressed, mode="w") as package, source.open("rb") as binary:
                package.addfile(entry, binary)

        with tarfile.open(archive, "r:gz") as package:
            member, = package.getmembers()
            if not member.isfile() or member.name != entry.name or member.mode != entry.mode:
                raise ValueError("Invalid Linux archive entry")
            with package.extractfile(member) as binary:
                if binary.read() != source.read_bytes():
                    raise ValueError("Linux binary verification failed")
        archive.replace(output)


if __name__ == "__main__":
    packageLinux(Path(sys.argv[1]), Path(sys.argv[2]))

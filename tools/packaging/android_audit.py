"""Portable, toolchain-free Android AAR and Maven metadata verification."""

from __future__ import annotations

import bz2
import hashlib
import io
import json
import lzma
import re
import stat
import struct
import xml.etree.ElementTree as ET
import zipfile
import zlib
from pathlib import Path, PurePosixPath

_ZIP_DECODE_ERRORS = (
    zipfile.BadZipFile,
    zlib.error,
    lzma.LZMAError,
    EOFError,
    NotImplementedError,
    UnicodeDecodeError,
    OSError,
    ValueError,
    OverflowError,
    struct.error,
)

CHECKSUM_SUFFIXES = frozenset({".md5", ".sha1", ".sha256", ".sha512"})
_MAX_ENTRY_UNCOMPRESSED_BYTES = 128 * 1024 * 1024
_MAX_TOTAL_UNCOMPRESSED_BYTES = 256 * 1024 * 1024
_MAX_ZIP_EXTRA_BYTES = 64

PROJECT_ROOT = Path(__file__).resolve().parents[2]
BLENG_VERSION = (PROJECT_ROOT / "VERSION").read_text(encoding="utf-8").strip()
ARTIFACT_PATH = Path(f"dev/blengine/bleng/{BLENG_VERSION}/bleng-{BLENG_VERSION}.aar")
DEFAULT_LIBRARY_NAME = "libbleng_ffi.so"
ANDROID_ABIS = ("arm64-v8a", "x86_64")
ELF_MACHINE = {"arm64-v8a": 183, "x86_64": 62}  # EM_AARCH64, EM_X86_64
FORBIDDEN = (
    "foreignprobe",
    "foreign_probe",
    "asyncprobe",
    "async_spike",
    "ffi_test",
    "test_harness",
    "toy",
)
REQUIRED_CLASSES = {
    "dev/blengine/bleng/rust/BlengSeam.class",
    "dev/blengine/bleng/rust/CompanionDeviceService.class",
    "dev/blengine/bleng/rust/CentralLifetime.class",
}
REQUIRED_CONSUMER_RULES = ("-keep class dev.blengine.bleng.rust.** { *; }",)


def artifact_path(version: str | None = None) -> Path:
    if version is None or version == BLENG_VERSION:
        return ARTIFACT_PATH
    return Path(f"dev/blengine/bleng/{version}/bleng-{version}.aar")


def validate_manifest(data: bytes) -> None:
    android = "{http://schemas.android.com/apk/res/android}"
    try:
        manifest = ET.fromstring(data)
    except (ET.ParseError, LookupError, ValueError) as error:
        raise RuntimeError("invalid AAR manifest") from error
    if manifest.tag != "manifest":
        raise RuntimeError(
            "unexpected AAR companion manifest or host-owned permissions"
        )
    if set(manifest.attrib) - {"package"}:
        raise RuntimeError(
            "unexpected AAR companion manifest or host-owned permissions"
        )
    if "package" in manifest.attrib and manifest.attrib["package"] not in {
        "dev.blengine.bleng.bindings",
        "dev.blengine.bleng.rust",
    }:
        raise RuntimeError(
            "unexpected AAR companion manifest or host-owned permissions"
        )
    forbidden_perm_tags = {
        "uses-permission",
        "uses-permission-sdk-23",
        "uses-permission-sdk-m",
    }
    for element in manifest.iter():
        if _xml_local_name(element.tag) in forbidden_perm_tags:
            raise RuntimeError(
                "unexpected AAR companion manifest or host-owned permissions"
            )
    uses_sdks: list[ET.Element] = []
    features: list[ET.Element] = []
    applications: list[ET.Element] = []
    for child in manifest:
        if child.tag == "uses-sdk":
            uses_sdks.append(child)
        elif child.tag == "uses-feature":
            features.append(child)
        elif child.tag == "application":
            applications.append(child)
        else:
            raise RuntimeError(
                "unexpected AAR companion manifest or host-owned permissions"
            )
    if len(uses_sdks) > 1 or len(features) != 1 or len(applications) != 1:
        raise RuntimeError(
            "unexpected AAR companion manifest or host-owned permissions"
        )
    if uses_sdks:
        uses_sdk = uses_sdks[0]
        allowed_sdk_attrs = {android + "minSdkVersion", android + "targetSdkVersion"}
        if (
            len(uses_sdk) != 0
            or not uses_sdk.attrib
            or set(uses_sdk.attrib) - allowed_sdk_attrs
            or not all(
                re.fullmatch(r"[1-9][0-9]{0,2}", val)
                for val in uses_sdk.attrib.values()
            )
        ):
            raise RuntimeError(
                "unexpected AAR companion manifest or host-owned permissions"
            )
        if (
            android + "minSdkVersion" in uses_sdk.attrib
            and android + "targetSdkVersion" in uses_sdk.attrib
            and int(uses_sdk.attrib[android + "minSdkVersion"])
            > int(uses_sdk.attrib[android + "targetSdkVersion"])
        ):
            raise RuntimeError(
                "unexpected AAR companion manifest or host-owned permissions"
            )
    feature = features[0]
    if len(feature) != 0 or feature.attrib != {
        android + "name": "android.software.companion_device_setup",
        android + "required": "false",
    }:
        raise RuntimeError(
            "unexpected AAR companion manifest or host-owned permissions"
        )
    application = applications[0]
    if application.attrib or len(application) != 1 or application[0].tag != "service":
        raise RuntimeError(
            "unexpected AAR companion manifest or host-owned permissions"
        )
    service = application[0]
    if (
        service.attrib
        != {
            android + "name": "dev.blengine.bleng.rust.CompanionDeviceService",
            android + "exported": "true",
            android + "permission": "android.permission.BIND_COMPANION_DEVICE_SERVICE",
        }
        or len(service) != 1
        or service[0].tag != "intent-filter"
    ):
        raise RuntimeError(
            "unexpected AAR companion manifest or host-owned permissions"
        )
    intent_filter = service[0]
    if (
        intent_filter.attrib
        or len(intent_filter) != 1
        or intent_filter[0].tag != "action"
    ):
        raise RuntimeError(
            "unexpected AAR companion manifest or host-owned permissions"
        )
    action = intent_filter[0]
    if len(action) != 0 or action.attrib != {
        android + "name": "android.companion.CompanionDeviceService"
    }:
        raise RuntimeError(
            "unexpected AAR companion manifest or host-owned permissions"
        )


def _ancestor_dirs(paths: set[str]) -> set[str]:
    ancestors: set[str] = set()
    for path in paths:
        parts = path.split("/")
        for i in range(1, len(parts)):
            ancestors.add("/".join(parts[:i]))
    return ancestors


def _decompress_exact(raw_comp: bytes, info: zipfile.ZipInfo, *, label: str) -> bytes:
    """Decompress one ZIP member to stream EOF within bounded size and verify exact size and CRC-32."""
    if info.file_size < 0 or info.file_size > _MAX_ENTRY_UNCOMPRESSED_BYTES:
        raise RuntimeError(
            f"corrupt {label} payload: {info.filename} (uncompressed size exceeds limit)"
        )
    method = info.compress_type
    limit = info.file_size + 1
    if method == zipfile.ZIP_STORED:
        if info.compress_size != info.file_size:
            raise RuntimeError(
                f"corrupt {label} payload: {info.filename} (stored size mismatch)"
            )
        data = raw_comp
    elif method == zipfile.ZIP_DEFLATED:
        decomp = zlib.decompressobj(-zlib.MAX_WBITS)
        data = decomp.decompress(raw_comp, limit)
        if len(data) > info.file_size or decomp.unconsumed_tail:
            raise RuntimeError(
                f"corrupt {label} payload: {info.filename} (DEFLATE stream exceeds declared file_size)"
            )
        data += decomp.flush()
        if not decomp.eof or decomp.unused_data or decomp.unconsumed_tail:
            raise RuntimeError(
                f"corrupt {label} payload: {info.filename} (truncated or trailing DEFLATE stream)"
            )
    elif method == zipfile.ZIP_BZIP2:
        decomp_bz2 = bz2.BZ2Decompressor()
        data = decomp_bz2.decompress(raw_comp, max_length=limit)
        if len(data) > info.file_size or not decomp_bz2.eof or decomp_bz2.unused_data:
            raise RuntimeError(
                f"corrupt {label} payload: {info.filename} (truncated, trailing, or oversized BZIP2 stream)"
            )
    else:
        raise RuntimeError(
            f"corrupt {label} payload: {info.filename} (unsupported compression method {method})"
        )
    if len(data) != info.file_size or (zlib.crc32(data) & 0xFFFFFFFF) != info.CRC:
        raise RuntimeError(
            f"corrupt {label} payload: {info.filename} (size or CRC-32 mismatch)"
        )
    return data


def _validate_zip_entries(
    archive: zipfile.ZipFile,
    *,
    label: str,
    allow_duplicate_files: bool = False,
) -> tuple[list[zipfile.ZipInfo], dict[str, bytes]]:
    """Fail closed on encrypted, symlink/special-mode, non-empty dir, traversal, LFH desync, truncation, or colliding ZIP entries."""
    file_paths: set[str] = set()
    dir_paths: set[str] = set()
    entries = archive.infolist()
    for info in entries:
        if info.orig_filename != info.filename or "\x00" in info.orig_filename:
            raise RuntimeError(
                f"NUL-truncated zip entry path in {label}: {info.orig_filename!r}"
            )
        if info.flag_bits & 0x1:
            raise RuntimeError(f"encrypted entry in {label}: {info.filename}")
        mode_type = (info.external_attr >> 16) & 0o170000
        if stat.S_ISLNK(mode_type):
            raise RuntimeError(f"symlink entry in {label}: {info.filename}")
        if mode_type != 0:
            if info.is_dir():
                if not stat.S_ISDIR(mode_type):
                    raise RuntimeError(
                        f"non-directory mode on dir entry in {label}: {info.filename}"
                    )
            elif not stat.S_ISREG(mode_type):
                raise RuntimeError(f"non-regular file mode in {label}: {info.filename}")
        raw_name = info.filename
        if info.is_dir():
            stripped = raw_name.removesuffix("/")
        else:
            if raw_name.endswith("/"):
                raise RuntimeError(
                    f"invalid zip entry path in {label}: {info.filename}"
                )
            stripped = raw_name
        raw_parts = stripped.split("/")
        posix = PurePosixPath(stripped)
        normalized = posix.as_posix()
        if (
            not stripped
            or raw_name.startswith("/")
            or "\\" in raw_name
            or ".." in posix.parts
            or "." in raw_parts
            or "" in raw_parts
            or not posix.parts
        ):
            raise RuntimeError(f"invalid zip entry path in {label}: {info.filename}")
        if info.is_dir():
            if normalized in dir_paths or normalized in file_paths:
                raise RuntimeError(
                    f"duplicate or colliding zip entry in {label}: {info.filename}"
                )
            dir_paths.add(normalized)
        else:
            if normalized in dir_paths:
                raise RuntimeError(
                    f"duplicate or colliding zip entry in {label}: {info.filename}"
                )
            if not allow_duplicate_files and normalized in file_paths:
                raise RuntimeError(f"duplicate zip entry in {label}: {info.filename}")
            file_paths.add(normalized)
    # Reject any file that also appears as an ancestor directory of another entry.
    all_ancestors = _ancestor_dirs(file_paths | dir_paths)
    collisions = file_paths & all_ancestors
    if collisions:
        raise RuntimeError(
            f"file/directory ancestor collision in {label}: {min(collisions)}"
        )

    # Verify contiguous Local File Headers covering [0, start_dir) with zero unreferenced LFHs,
    # matching LFH/CD metadata, full stream-EOF decompression, exact file_size, and CRC-32.
    fp = archive.fp
    if fp is None or archive.start_dir < 0:
        raise RuntimeError(f"corrupt {label} payload: invalid central directory offset")
    payloads: dict[str, bytes] = {}
    cursor = 0
    total_uncompressed = 0
    saved_pos = fp.tell()
    try:
        fp.seek(0, io.SEEK_END)
        archive_size = fp.tell()
        if archive.start_dir > archive_size:
            raise RuntimeError(f"corrupt {label} payload: central directory beyond EOF")
        for info in sorted(entries, key=lambda item: item.header_offset):
            if (
                info.header_offset < 0
                or info.header_offset >= archive.start_dir
                or info.header_offset != cursor
            ):
                raise RuntimeError(
                    f"corrupt {label} payload: unreferenced or misaligned LFH before {info.filename}"
                )
            if (
                info.file_size < 0
                or info.file_size > _MAX_ENTRY_UNCOMPRESSED_BYTES
                or total_uncompressed + info.file_size > _MAX_TOTAL_UNCOMPRESSED_BYTES
            ):
                raise RuntimeError(
                    f"corrupt {label} payload: uncompressed size exceeds limit for {info.filename}"
                )
            total_uncompressed += info.file_size
            fp.seek(info.header_offset)
            lfh = fp.read(30)
            if len(lfh) != 30 or lfh[:4] != b"PK\x03\x04":
                raise RuntimeError(
                    f"corrupt {label} payload: invalid local file header for {info.filename}"
                )
            (
                _ver,
                lfh_flags,
                lfh_method,
                _mtime,
                _mdate,
                lfh_crc,
                lfh_comp_size,
                lfh_uncomp_size,
                lfh_name_len,
                lfh_extra_len,
            ) = struct.unpack("<HHHHHIIIHH", lfh[4:])
            if lfh_extra_len > _MAX_ZIP_EXTRA_BYTES:
                raise RuntimeError(
                    f"corrupt {label} payload: oversized LFH extra field for {info.filename}"
                )
            lfh_name = fp.read(lfh_name_len)
            lfh_extra = fp.read(lfh_extra_len)
            if len(lfh_name) != lfh_name_len or len(lfh_extra) != lfh_extra_len:
                raise RuntimeError(
                    f"corrupt {label} payload: truncated local header for {info.filename}"
                )
            expected_name_bytes = info.orig_filename.encode(
                "utf-8" if (info.flag_bits & 0x800) else "cp437"
            )
            if (
                lfh_flags != info.flag_bits
                or lfh_method != info.compress_type
                or lfh_name != expected_name_bytes
            ):
                raise RuntimeError(
                    f"corrupt {label} payload: LFH/CD metadata mismatch for {info.filename}"
                )
            has_dd = bool(lfh_flags & 0x08)
            if has_dd:
                if (
                    lfh_crc not in {0, info.CRC}
                    or lfh_comp_size not in {0, info.compress_size}
                    or lfh_uncomp_size not in {0, info.file_size}
                ):
                    raise RuntimeError(
                        f"corrupt {label} payload: LFH/CD size mismatch for {info.filename}"
                    )
            else:
                if (
                    lfh_crc != info.CRC
                    or lfh_comp_size != info.compress_size
                    or lfh_uncomp_size != info.file_size
                ):
                    raise RuntimeError(
                        f"corrupt {label} payload: LFH/CD size mismatch for {info.filename}"
                    )
            if (
                info.compress_size < 0
                or info.file_size < 0
                or fp.tell() + info.compress_size > archive.start_dir
            ):
                raise RuntimeError(
                    f"corrupt {label} payload: invalid entry bounds for {info.filename}"
                )
            raw_comp = fp.read(info.compress_size)
            if len(raw_comp) != info.compress_size:
                raise RuntimeError(
                    f"corrupt {label} payload: truncated data for {info.filename}"
                )
            try:
                data = _decompress_exact(raw_comp, info, label=label)
            except _ZIP_DECODE_ERRORS as error:
                if info.is_dir():
                    raise RuntimeError(
                        f"corrupt directory entry in {label}: {info.filename}"
                    ) from error
                raise RuntimeError(
                    f"corrupt {label} payload: {info.filename} ({error})"
                ) from error
            except RuntimeError:
                if info.is_dir():
                    raise RuntimeError(
                        f"non-empty directory entry in {label}: {info.filename}"
                    )
                raise
            if info.is_dir():
                if (
                    info.file_size != 0
                    or info.CRC != 0
                    or (
                        info.compress_type == zipfile.ZIP_STORED
                        and info.compress_size != 0
                    )
                    or data
                ):
                    raise RuntimeError(
                        f"non-empty directory entry in {label}: {info.filename}"
                    )
            else:
                payloads.setdefault(info.filename, data)
            if has_dd:
                sig = fp.read(4)
                if len(sig) != 4:
                    raise RuntimeError(
                        f"corrupt {label} payload: truncated data descriptor for {info.filename}"
                    )
                if sig == b"PK\x07\x08":
                    dd_rest = fp.read(12)
                    if len(dd_rest) != 12:
                        raise RuntimeError(
                            f"corrupt {label} payload: truncated data descriptor for {info.filename}"
                        )
                    dd_crc, dd_comp, dd_uncomp = struct.unpack("<III", dd_rest)
                else:
                    dd_rest = fp.read(8)
                    if len(dd_rest) != 8:
                        raise RuntimeError(
                            f"corrupt {label} payload: truncated data descriptor for {info.filename}"
                        )
                    dd_crc, dd_comp, dd_uncomp = struct.unpack("<III", sig + dd_rest)
                if (dd_crc, dd_comp, dd_uncomp) != (
                    info.CRC,
                    info.compress_size,
                    info.file_size,
                ):
                    raise RuntimeError(
                        f"corrupt {label} payload: data descriptor mismatch for {info.filename}"
                    )
            cursor = fp.tell()
        if cursor != archive.start_dir:
            raise RuntimeError(
                f"corrupt {label} payload: trailing unreferenced data before central directory"
            )
        # Verify contiguous Central Directory headers and exact 22-byte EOCD covering
        # [archive.start_dir, archive_size) with concat == 0 and zero trailing/comment bytes.
        cd_cursor = archive.start_dir
        for info in entries:
            fp.seek(cd_cursor)
            cdh = fp.read(46)
            if len(cdh) != 46 or cdh[:4] != b"PK\x01\x02":
                raise RuntimeError(
                    f"corrupt {label} payload: invalid central directory header for {info.filename}"
                )
            (
                _ver_made,
                _ver_need,
                cd_flags,
                cd_method,
                _mtime,
                _mdate,
                cd_crc,
                cd_comp,
                cd_uncomp,
                cd_name_len,
                cd_extra_len,
                cd_comment_len,
                cd_disk_start,
                _int_attr,
                _ext_attr,
                cd_rel_offset,
            ) = struct.unpack("<HHHHHHIIIHHHHHII", cdh[4:])
            if (
                cd_disk_start != 0
                or cd_comment_len != 0
                or cd_extra_len > _MAX_ZIP_EXTRA_BYTES
                or cd_rel_offset != info.header_offset
                or cd_flags != info.flag_bits
                or cd_method != info.compress_type
                or cd_crc != info.CRC
                or cd_comp != info.compress_size
                or cd_uncomp != info.file_size
            ):
                raise RuntimeError(
                    f"corrupt {label} payload: central directory mismatch for {info.filename}"
                )
            expected_name_bytes = info.orig_filename.encode(
                "utf-8" if (info.flag_bits & 0x800) else "cp437"
            )
            cd_name = fp.read(cd_name_len)
            cd_extra = fp.read(cd_extra_len)
            if cd_name != expected_name_bytes or len(cd_extra) != cd_extra_len:
                raise RuntimeError(
                    f"corrupt {label} payload: central directory entry mismatch for {info.filename}"
                )
            cd_cursor = fp.tell()
        eocd_offset = cd_cursor
        fp.seek(eocd_offset)
        eocd = fp.read(22)
        if len(eocd) != 22 or eocd[:4] != b"PK\x05\x06":
            raise RuntimeError(
                f"corrupt {label} payload: missing or non-contiguous EOCD"
            )
        (
            disk_num,
            disk_cd,
            entries_disk,
            entries_total,
            cd_size,
            cd_offset,
            comment_len,
        ) = struct.unpack("<HHHHIIH", eocd[4:])
        if (
            disk_num != 0
            or disk_cd != 0
            or entries_disk != len(entries)
            or entries_total != len(entries)
            or cd_offset != archive.start_dir
            or cd_size != eocd_offset - archive.start_dir
            or comment_len != 0
            or eocd_offset + 22 != archive_size
        ):
            raise RuntimeError(
                f"corrupt {label} payload: EOCD layout or trailing data mismatch"
            )
    except _ZIP_DECODE_ERRORS as error:
        raise RuntimeError(f"corrupt {label} payload: {error}") from error
    finally:
        try:
            fp.seek(saved_pos)
        except OSError:
            pass
    return entries, payloads


def validate_classes(data: bytes) -> None:
    try:
        with zipfile.ZipFile(io.BytesIO(data)) as classes:
            entries, payloads = _validate_zip_entries(classes, label="AAR classes.jar")
            names = [info.filename for info in entries if not info.is_dir()]
            dir_names = {
                info.filename.removesuffix("/") for info in entries if info.is_dir()
            }
            missing = REQUIRED_CLASSES - set(names)
            if missing:
                raise RuntimeError(f"AAR lacks required Java seams: {sorted(missing)}")
            if len(names) != len(set(names)):
                raise RuntimeError("duplicate entry in AAR classes.jar")
            for name in names:
                if any(token in name.lower() for token in FORBIDDEN):
                    raise RuntimeError(f"probe/test class in BLEngine AAR: {name}")
                if re.sub(r"\$[\w$]+\.class$", ".class", name) not in REQUIRED_CLASSES:
                    raise RuntimeError(f"unexpected AAR classes.jar entry: {name}")
                if re.search(
                    rb"dev/bleng_(core|ffi)/|com/sun/jna/|kotlin(x)?/",
                    payloads[name],
                ):
                    raise RuntimeError(f"test-only reference in AAR class: {name}")
            extra_dirs = dir_names - _ancestor_dirs(set(names))
            if extra_dirs:
                raise RuntimeError(
                    f"unexpected directory entries in AAR classes.jar: {sorted(extra_dirs)}"
                )
    except _ZIP_DECODE_ERRORS as error:
        raise RuntimeError(f"corrupt AAR classes.jar: {error}") from error


def validate_aar_payload(
    archive: zipfile.ZipFile, library_name: str = DEFAULT_LIBRARY_NAME
) -> None:
    """Validate the portable AAR contract even on hosts without an Android toolchain."""
    expected_images = {f"jni/{abi}/{library_name}" for abi in ANDROID_ABIS}
    entries, payloads = _validate_zip_entries(
        archive, label="AAR archive", allow_duplicate_files=True
    )
    names = [info.filename for info in entries if not info.is_dir()]
    dir_names = {info.filename.removesuffix("/") for info in entries if info.is_dir()}
    images = {name for name in names if name.endswith(".so")}
    if images != expected_images or any(names.count(name) != 1 for name in images):
        raise RuntimeError(
            f"AAR must contain one BLEngine Rust image per ABI: {sorted(images)}"
        )
    required = {"AndroidManifest.xml", "classes.jar", "proguard.txt"}
    allowed = (
        required
        | expected_images
        | {
            "R.txt",
            "META-INF/com/android/build/gradle/aar-metadata.properties",
        }
    )
    if len(names) != len(set(names)) or required - set(names) or set(names) - allowed:
        raise RuntimeError(
            f"unexpected AAR entries: missing={sorted(required - set(names))}, "
            f"extra={sorted(set(names) - allowed)}, duplicates={len(names) - len(set(names))}"
        )
    extra_dirs = dir_names - _ancestor_dirs(set(names))
    if extra_dirs:
        raise RuntimeError(f"unexpected AAR directories: {sorted(extra_dirs)}")
    try:
        manifest_bytes = payloads["AndroidManifest.xml"]
        classes_bytes = payloads["classes.jar"]
        rules_text = payloads["proguard.txt"].decode("utf-8")
    except _ZIP_DECODE_ERRORS as error:
        raise RuntimeError(f"corrupt AAR archive payload: {error}") from error
    validate_manifest(manifest_bytes)
    validate_classes(classes_bytes)
    if re.search(r"\r(?!\n)|[\x0b\x0c\x1c-\x1e\x85\u2028\u2029]", rules_text):
        raise RuntimeError("unsupported line-break character in AAR proguard.txt")
    rules = [line.removesuffix("\r") for line in rules_text.split("\n")]
    active = [line.partition("#")[0].strip() for line in rules]
    if tuple(filter(None, active)) != REQUIRED_CONSUMER_RULES:
        raise RuntimeError(f"unexpected AAR consumer rules: {active}")
    for abi in ANDROID_ABIS:
        image = f"jni/{abi}/{library_name}"
        data = payloads[image]
        if (
            len(data) < 64
            or not data.startswith(b"\x7fELF\x02\x01\x01")  # ELF64, LE, EV_CURRENT
            or int.from_bytes(data[16:18], "little") != 3  # ET_DYN
            or int.from_bytes(data[18:20], "little") != ELF_MACHINE[abi]
        ):
            raise RuntimeError(f"wrong ELF for {abi}: {image}")


def checksum_base(path: Path) -> Path:
    """Return the sibling base artifact for a checksum sidecar, rejecting invalid names."""
    suffix = path.suffix
    if suffix not in CHECKSUM_SUFFIXES:
        raise RuntimeError(f"unsupported Maven checksum sidecar: {path.name}")
    base_name = path.name[: -len(suffix)]
    if not base_name or base_name in {".", ".."}:
        raise RuntimeError(f"invalid Maven checksum sidecar name: {path.name}")
    return path.parent / base_name


def _xml_local_name(tag: str) -> str:
    return tag.rsplit("}", 1)[-1]


def _xml_leaf_text(element: ET.Element, label: str) -> str:
    """Return text of a child-free XML element, rejecting empty or mixed-content nodes."""
    if len(element) != 0 or element.text is None:
        raise RuntimeError(
            f"invalid empty or mixed-content XML element in {label}: {element.tag}"
        )
    return element.text


def _reject_duplicate_json_keys(pairs: list[tuple[str, object]]) -> dict[str, object]:
    result: dict[str, object] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key: {key!r}")
        result[key] = value
    return result


def validate_checksum_sidecar(path: Path) -> None:
    """Verify one Maven checksum sidecar matches its sibling base artifact."""
    suffix = path.suffix
    base = checksum_base(path)
    try:
        if path.is_symlink() or not path.is_file():
            raise RuntimeError(f"invalid Maven checksum sidecar: {path.name}")
        if base.is_symlink() or not base.is_file():
            raise RuntimeError(
                f"orphan Maven checksum sidecar without base file: {path.name}"
            )
        recorded = path.read_text(encoding="ascii").strip()
        actual = hashlib.new(suffix[1:], base.read_bytes()).hexdigest()
    except UnicodeDecodeError as error:
        raise RuntimeError(f"non-ASCII Maven checksum sidecar: {path.name}") from error
    except OSError as error:
        raise RuntimeError(
            f"cannot read Maven checksum sidecar {path.name}: {error}"
        ) from error
    if recorded != actual:
        raise RuntimeError(f"Maven checksum mismatch for {path.name}")


def validate_maven_metadata(
    path: Path, *, group: str, artifact: str, version: str
) -> None:
    """Verify `maven-metadata.xml` names only the single expected coordinate/version."""
    try:
        if path.is_symlink() or not path.is_file():
            raise RuntimeError(f"invalid Maven metadata XML: {path.name}")
        root = ET.parse(path).getroot()
    except (ET.ParseError, LookupError, ValueError, OSError) as error:
        raise RuntimeError(f"invalid Maven metadata XML: {path.name}") from error
    if _xml_local_name(root.tag) != "metadata":
        raise RuntimeError(f"unexpected root tag in {path.name}")
    groups: list[ET.Element] = []
    artifacts: list[ET.Element] = []
    versionings: list[ET.Element] = []
    for child in root:
        local = _xml_local_name(child.tag)
        if local == "groupId":
            groups.append(child)
        elif local == "artifactId":
            artifacts.append(child)
        elif local == "versioning":
            versionings.append(child)
        else:
            raise RuntimeError(f"unexpected element in {path.name}: {child.tag}")
    if (
        len(groups) != 1
        or _xml_leaf_text(groups[0], path.name) != group
        or len(artifacts) != 1
        or _xml_leaf_text(artifacts[0], path.name) != artifact
    ):
        raise RuntimeError(f"unexpected coordinate in {path.name}")
    if len(versionings) != 1:
        raise RuntimeError(f"missing or duplicate versioning in {path.name}")
    versioning = versionings[0]
    latests: list[ET.Element] = []
    releases: list[ET.Element] = []
    versions_blocks: list[ET.Element] = []
    last_updateds: list[ET.Element] = []
    for child in versioning:
        local = _xml_local_name(child.tag)
        if local == "latest":
            latests.append(child)
        elif local == "release":
            releases.append(child)
        elif local == "versions":
            versions_blocks.append(child)
        elif local == "lastUpdated":
            last_updateds.append(child)
        else:
            raise RuntimeError(
                f"unexpected versioning element in {path.name}: {child.tag}"
            )
    if (
        len(latests) > 1
        or len(releases) > 1
        or len(last_updateds) > 1
        or len(versions_blocks) != 1
    ):
        raise RuntimeError(f"duplicate or missing versioning tags in {path.name}")
    if latests and _xml_leaf_text(latests[0], path.name) != version:
        raise RuntimeError(f"unexpected latest version in {path.name}")
    if releases and _xml_leaf_text(releases[0], path.name) != version:
        raise RuntimeError(f"unexpected release version in {path.name}")
    if last_updateds:
        _xml_leaf_text(last_updateds[0], path.name)
    versions: list[str] = []
    for child in versions_blocks[0]:
        if _xml_local_name(child.tag) != "version":
            raise RuntimeError(
                f"unexpected element under versions in {path.name}: {child.tag}"
            )
        versions.append(_xml_leaf_text(child, path.name))
    if versions != [version]:
        raise RuntimeError(
            f"unexpected version list in {path.name}: expected {version!r}, got {versions!r}"
        )


def audit_maven(root: Path, *, version: str | None = None) -> None:
    """Gradle reads .module in preference to the POM. Both must be dependency-free."""
    expected_version = BLENG_VERSION if version is None else version
    aar = root / artifact_path(expected_version)
    pom = aar.with_suffix(".pom")
    module = aar.with_suffix(".module")
    metadata_xml = aar.parent.parent / "maven-metadata.xml"
    published = {aar, pom, module, metadata_xml}
    sidecars: list[Path] = []
    entries: list[Path] = []

    def _walk(directory: Path) -> None:
        try:
            children = sorted(directory.iterdir())
        except OSError as error:
            raise RuntimeError(
                f"cannot read Maven repository directory {directory}: {error}"
            ) from error
        for child in children:
            entries.append(child)
            try:
                is_sym = child.is_symlink()
                is_dir = False if is_sym else child.is_dir()
            except OSError as error:
                raise RuntimeError(
                    f"cannot inspect Maven repository entry {child}: {error}"
                ) from error
            if is_sym:
                raise RuntimeError(
                    f"symlink in Maven repository: {child.relative_to(root)}"
                )
            if is_dir:
                _walk(child)

    _walk(root)
    allowed_dirs: set[Path] = set()
    cur = aar.parent
    while cur != root and cur.is_relative_to(root):
        allowed_dirs.add(cur)
        cur = cur.parent
    for path in sorted(entries):
        if path.is_dir():
            if path not in allowed_dirs:
                raise RuntimeError(
                    f"unexpected Maven directory: {path.relative_to(root)}"
                )
            continue
        if not path.is_file():
            raise RuntimeError(
                f"special file in Maven repository: {path.relative_to(root)}"
            )
        base = checksum_base(path) if path.suffix in CHECKSUM_SUFFIXES else path
        if base not in published:
            raise RuntimeError(f"unexpected Maven artifact: {path.relative_to(root)}")
        if path.suffix in CHECKSUM_SUFFIXES:
            sidecars.append(path)
    try:
        for required in (aar, pom, module):
            if required.is_symlink() or not required.is_file():
                raise RuntimeError(
                    f"missing Maven artifact: {required.relative_to(root)}"
                )
        if metadata_xml.is_symlink() or (
            metadata_xml.exists() and not metadata_xml.is_file()
        ):
            raise RuntimeError(
                f"invalid Maven metadata entry: {metadata_xml.relative_to(root)}"
            )
        has_metadata = metadata_xml.is_file()
    except OSError as error:
        raise RuntimeError(
            f"cannot inspect Maven repository {root}: {error}"
        ) from error
    if has_metadata:
        validate_maven_metadata(
            metadata_xml,
            group="dev.blengine",
            artifact="bleng",
            version=expected_version,
        )
    for sidecar in sidecars:
        validate_checksum_sidecar(sidecar)
    try:
        project = ET.parse(pom).getroot()
        metadata = json.loads(
            module.read_text(encoding="utf-8"),
            object_pairs_hook=_reject_duplicate_json_keys,
        )
    except (
        ET.ParseError,
        LookupError,
        ValueError,
        OSError,
    ) as error:
        raise RuntimeError("invalid Android Maven metadata") from error
    pom_groups = project.findall("{*}groupId")
    pom_artifacts = project.findall("{*}artifactId")
    pom_versions = project.findall("{*}version")
    pom_packagings = project.findall("{*}packaging")
    if (
        _xml_local_name(project.tag) != "project"
        or len(pom_groups) != 1
        or _xml_leaf_text(pom_groups[0], pom.name) != "dev.blengine"
        or len(pom_artifacts) != 1
        or _xml_leaf_text(pom_artifacts[0], pom.name) != "bleng"
        or len(pom_versions) != 1
        or _xml_leaf_text(pom_versions[0], pom.name) != expected_version
        or len(pom_packagings) != 1
        or _xml_leaf_text(pom_packagings[0], pom.name) != "aar"
        or project.find(".//{*}dependency") is not None
        or project.find(".//{*}parent") is not None
        or project.find(".//{*}relocation") is not None
        or project.find(".//{*}repository") is not None
        or project.find(".//{*}repositories") is not None
        or project.find(".//{*}pluginRepository") is not None
        or project.find(".//{*}pluginRepositories") is not None
    ):
        raise RuntimeError("expected a dependency-free dev.blengine:bleng AAR POM")
    if not isinstance(metadata, dict):
        raise RuntimeError("invalid Android Maven metadata")  # noqa: TRY004
    component = metadata.get("component")
    if (
        not isinstance(component, dict)
        or "url" in component
        or component.get("group") != "dev.blengine"
        or component.get("module") != "bleng"
        or component.get("version") != expected_version
    ):
        raise RuntimeError("unexpected Gradle module coordinate")
    try:
        aar_bytes = aar.read_bytes()
    except OSError as error:
        raise RuntimeError(f"cannot read Maven AAR {aar}: {error}") from error
    aar_size = len(aar_bytes)
    aar_hashes = {
        algo: hashlib.new(algo, aar_bytes).hexdigest()
        for algo in ("sha256", "sha512", "sha1", "md5")
    }
    variants = metadata.get("variants")
    if not isinstance(variants, list):
        raise RuntimeError("invalid Android Maven metadata")  # noqa: TRY004
    usages = set()
    allowed_file_keys = {"name", "url", "size", "sha512", "sha256", "sha1", "md5"}
    for variant in variants:
        if not isinstance(variant, dict):
            raise RuntimeError("invalid Android Maven metadata")  # noqa: TRY004
        attributes = variant.get("attributes")
        if not isinstance(attributes, dict):
            raise RuntimeError("invalid Android Maven metadata")  # noqa: TRY004
        usage = attributes.get("org.gradle.usage")
        if not isinstance(usage, str):
            raise RuntimeError("invalid Android Maven metadata")  # noqa: TRY004
        usages.add(usage)
        files = variant.get("files")
        bad_deps = (
            ("dependencies" in variant and variant["dependencies"] != [])
            or (
                "dependencyConstraints" in variant
                and variant["dependencyConstraints"] != []
            )
            or ("capabilities" in variant and variant["capabilities"] != [])
            or "available-at" in variant
        )
        file_ok = (
            isinstance(files, list)
            and len(files) == 1
            and isinstance(files[0], dict)
            and not (set(files[0]) - allowed_file_keys)
            and files[0].get("name") == aar.name
            and files[0].get("url") == aar.name
            and files[0].get("sha256") == aar_hashes["sha256"]
            and (
                "size" not in files[0]
                or (type(files[0]["size"]) is int and files[0]["size"] == aar_size)
            )
            and all(
                algo not in files[0] or files[0][algo] == aar_hashes[algo]
                for algo in ("sha512", "sha1", "md5")
            )
        )
        if bad_deps or not file_ok:
            raise RuntimeError(
                f"expected only the audited AAR in Gradle variant {variant.get('name')}"
            )
    if usages != {"java-api", "java-runtime"}:
        raise RuntimeError("expected Gradle API and runtime variants")
    print(
        f"bleng_maven_audit=dev.blengine:bleng:{expected_version} dependency-free",
        flush=True,
    )

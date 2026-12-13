"""The Android TV player (docs/android.md): one APK per game, holding the
engine compiled for Android and the game converted from your own disc.

    director64 android build --game SLUG     dist/<slug>/<source>/director64-<slug>.apk
    director64 android install --game SLUG   adb install it

The game is converted from its disc image (src/director64/convert.py) into
build/<slug>/<source>/converted/, which the web build shares. Android staging
compacts its media blobs, which ship uncompressed for mapping in the APK.
The APK contains the converted game and
must not be redistributed.
"""

from __future__ import annotations

import argparse
import json
import os
import shlex
import shutil
import subprocess
import time
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape

from . import runtime_build
from .android_packs import stage_packs
from .build_lock import conversion
from .convert import convert, source_digest
from .project import GameSpec, container_engine

IMAGE = "director64-android:local"
# The projector runs 32-bit and 64-bit ARM userlands alike; x86_64 serves the
# emulator.
ABIS = {
    "armeabi-v7a": "armv7a-linux-androideabi",
    "arm64-v8a": "aarch64-linux-android",
    "x86_64": "x86_64-linux-android",
}
MIN_SDK = 28
TARGET_SDK = 34
# Decoded images the compositor keeps; the browser's 192 MiB is too much
# beside a 2 GiB TV's system.
IMAGE_BUDGET = 96 * 1024 * 1024
HOST_SOURCES = (
    "platforms/android/jni/main.c",
    "platforms/android/jni/gl_renderer.c",
    "platforms/android/jni/packs.c",
    "platforms/android/jni/json.c",
    "platforms/android/jni/mixer.c",
    "platforms/android/jni/decode.c",
    "platforms/android/jni/video.c",
)
LIBS = ("-landroid", "-lEGL", "-lGLESv3", "-llog", "-lz", "-laaudio", "-lmediandk", "-lm")
KEYSTORE = (
    Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config")) / "director64/android.keystore"
)
KEYSTORE_PASSWORD = "director64"


def run_container(root: Path, script: str) -> None:
    KEYSTORE.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        [
            container_engine(),
            "run",
            "--rm",
            "--network=none",
            "--user",
            f"{os.getuid()}:{os.getgid()}",
            "--env",
            "HOME=/tmp",
            "--volume",
            f"{root}:/workdir",
            "--volume",
            f"{KEYSTORE.parent}:/keystore",
            "--workdir",
            "/workdir",
            IMAGE,
            "sh",
            "-ec",
            script,
        ],
        check=True,
    )


def library(game: GameSpec) -> str:
    return "d64_" + game.slug.replace("-", "_")


def launcher_title(game: GameSpec) -> str:
    """A short TV label; the catalog keeps the game's full title."""
    return game.data.get("android", {}).get("title", game.data["title"])


# ---- The engine ----


def makefile(game: GameSpec, output: Path, abis: list[str], *, validation: bool = False) -> Path:
    """The game's runtime as make rules: the shared C engine sources and flags
    (runtime_build.py), with the Android host."""
    root = game.root
    gen = output / "gen"
    gen.mkdir(parents=True, exist_ok=True)
    header = runtime_build.profile_header(game)
    if not (gen / "game_profile.h").is_file() or (gen / "game_profile.h").read_text() != header:
        (gen / "game_profile.h").write_text(header)
    sources = runtime_build.runtime_sources(game) + list(HOST_SOURCES)
    flags = runtime_build.runtime_flags(game, output) + [
        "-O3",
        "-flto=thin",
        "-DDIRECTOR64_ANDROID_GL=1",
        "-Iplatforms/android/jni",
        f"-DWEB_IMAGE_BUDGET={IMAGE_BUDGET}u",
        "-fPIC",
        "-fvisibility=hidden",
        "-ffunction-sections",
        "-fdata-sections",
        "-g",
        # Large bitmap draws split their rows across the TV's cores (compositor.c).
        "-fopenmp",
    ]
    if validation:
        flags.append("-DDIRECTOR64_ANDROID_VALIDATION=1")
    abi_flags = {
        # Ensure NEON SIMD is active for both the compositor kernels and libwebp.
        "armeabi-v7a": "-mfpu=neon",
        "arm64-v8a": "",
        "x86_64": "",
    }
    flags_text = " ".join(shlex.quote(f) for f in flags)
    rel = output.relative_to(root).as_posix()
    lines = ["NDK_BIN := $(ANDROID_NDK)/toolchains/llvm/prebuilt/linux-x86_64/bin", ".SUFFIXES:"]
    targets = []
    for abi in abis:
        cc = f"$(NDK_BIN)/clang --target={ABIS[abi]}{MIN_SDK}"
        extra = f" {abi_flags[abi]}" if abi_flags.get(abi) else ""
        objects = []
        for source in sources:
            obj = f"{rel}/obj/{abi}/{source.removesuffix('.c').replace('/', '__')}.o"
            objects.append(obj)
            lines += [
                f"{obj}: {source} {rel}/Makefile",
                "\t@mkdir -p $(dir $@)",
                f"\t{cc} {flags_text}{extra} -MMD -MP -c {source} -o $@",
                f"-include {obj.removesuffix('.o')}.d",
            ]
        lib = f"{rel}/lib/{abi}/lib{library(game)}.so"
        # The unstripped library stays beside the build for simpleperf --symfs.
        symbols = f"{rel}/symbols/{abi}/lib{library(game)}.so"
        lines += [
            f"{lib}: {' '.join(objects)}",
            "\t@mkdir -p $(dir $@) $(dir " + symbols + ")",
            f"\t{cc} -shared -flto=thin -Wl,--gc-sections -Wl,-z,max-page-size=16384 "
            f"-Wl,--build-id -Wl,--exclude-libs,ALL -fopenmp -static-openmp "
            f"-o {symbols} $^ {' '.join(LIBS)}",
            f"\t$(NDK_BIN)/llvm-strip --strip-unneeded -o $@ {symbols}",
        ]
        targets.append(lib)
    lines.insert(2, "all: " + " ".join(targets))
    path = output / "Makefile"
    text = "\n".join(lines) + "\n"
    if not path.is_file() or path.read_text() != text:
        path.write_text(text)
    return path


_COVER_EXTENSIONS = (".png", ".jpg", ".jpeg", ".webp", ".bmp", ".tif", ".tiff")
_ARTWORK_SKIP_TOKENS = (
    "back",
    "disc",
    "cd",
    "spine",
    "inside",
    "poster",
    "gameplay",
    "ring",
    "full",
    "schachteltheater",
)


def _artwork_rank(path: Path) -> tuple[int, int, str]:
    stem = path.stem.lower()
    ext = path.suffix.lower()
    ext_rank = 0 if ext in {".png", ".jpg", ".jpeg", ".webp"} else 1
    if "cover" in stem:
        tier = 0
    elif "jewelcase_front" in stem or "case_front" in stem:
        tier = 1
    elif "front" in stem:
        tier = 2
    else:
        tier = 3
    return (tier, ext_rank, path.name.lower())


def cover(game: GameSpec) -> Path | None:
    """The game's box art: local games/<slug>/cover.*, falling back to the front
    cover image under media/<slug>/artwork/ (both local, never committed)."""
    found = sorted(p for p in game.directory.glob("cover.*") if p.is_file())
    if found:
        return found[0]
    art_dir = game.root / "media" / game.slug / "artwork"
    if not art_dir.is_dir():
        return None
    images = [
        p for p in art_dir.iterdir()
        if p.is_file() and p.suffix.lower() in _COVER_EXTENSIONS
    ]
    candidates = [
        p for p in images
        if not any(token in p.stem.lower() for token in _ARTWORK_SKIP_TOKENS)
    ]
    if not candidates:
        return None
    return min(candidates, key=_artwork_rank)


def artwork(game: GameSpec, res: Path) -> None:
    """The launcher's icon and Google TV banner, when ImageMagick is there
    (otherwise the player's own): with the game's box art, the cover as the
    icon and beside the title on the banner; without, the title alone."""
    magick = shutil.which("magick")
    if not magick:
        return
    font = str(game.root / runtime_build.FONT)
    art = cover(game)
    title = [
        "(",
        "-size",
        "262x240" if art else "560x220",
        "-background",
        "none",
        "-fill",
        "white",
        "-font",
        font,
        "-gravity",
        "center",
        f"caption:{launcher_title(game)}",
        ")",
    ]
    banner = res / "drawable-xhdpi/banner.png"
    banner.parent.mkdir(parents=True, exist_ok=True)
    icon = res / "drawable-xhdpi/icon.png"
    icon.parent.mkdir(parents=True, exist_ok=True)
    if art:
        subprocess.run(
            [
                magick,
                str(art),
                "-resize",
                "192x192",
                "-background",
                "#101418",
                "-gravity",
                "center",
                "-extent",
                "192x192",
                "-depth",
                "8",
                "-strip",
                str(icon),
            ],
            check=True,
        )
        # The cover, blurred and darkened, fills the banner; the cover itself
        # stands on the left and the title on the right.
        layout = [
            str(art),
            "-resize",
            "640x360^",
            "-gravity",
            "center",
            "-extent",
            "640x360",
            "-blur",
            "0x12",
            "-fill",
            "#000000",
            "-colorize",
            "55%",
            "(",
            str(art),
            "-resize",
            "x312",
            ")",
            "-gravity",
            "west",
            "-geometry",
            "+24+0",
            "-composite",
            *title,
            "-gravity",
            "east",
            "-geometry",
            "+18-20",
            "-composite",
        ]
    else:
        subprocess.run(
            [
                magick,
                "-size",
                "192x192",
                "gradient:#1b2735-#090a0f",
                "(",
                "-size",
                "144x128",
                "-background",
                "none",
                "-fill",
                "white",
                "-font",
                font,
                "-gravity",
                "center",
                f"caption:{launcher_title(game)}",
                ")",
                "-gravity",
                "center",
                "-composite",
                "-depth",
                "8",
                "-strip",
                str(icon),
            ],
            check=True,
        )
        layout = [
            "-size",
            "640x360",
            "gradient:#1b2735-#090a0f",
            *title,
            "-gravity",
            "north",
            "-geometry",
            "+0+40",
            "-composite",
        ]
    subprocess.run(
        [
            magick,
            *layout,
            "-font",
            font,
            "-fill",
            "#9fb3c8",
            "-pointsize",
            "36",
            "-gravity",
            "southeast" if art else "south",
            "-annotate",
            "+28+22" if art else "+0+28",
            "Director64",
            "-depth",
            "8",
            "-strip",
            str(banner),
        ],
        check=True,
    )


def place(source: Path, target: Path) -> None:
    """A large file in the staging tree without copying it."""
    target.unlink(missing_ok=True)
    try:
        os.link(source, target)
    except OSError:
        shutil.copyfile(source, target)


# ---- The APK ----


def version_code() -> int:
    """Minutes since 2026: every build installs as an update, and the TV's
    launcher only reloads an app's icon and banner when this changes."""
    return int(time.time() - 1767225600) // 60


def package_name(game: GameSpec, *, validation: bool = False) -> str:
    return "org.director64.tv." + game.slug.replace("-", "_") + (
        ".validation" if validation else ""
    )


def apk_path(game: GameSpec, *, validation: bool = False) -> Path:
    suffix = "-validation" if validation else ""
    return game.dist / f"director64-{game.slug}{suffix}.apk"


def apk_receipt_path(game: GameSpec, *, validation: bool = False) -> Path:
    return apk_path(game, validation=validation).with_suffix(".apk.json")


def apk_input_digest(game: GameSpec, abis: list[str], *, validation: bool = False) -> str:
    """Inputs to this APK, separate from the reusable converted asset packs."""
    import hashlib

    root = game.root
    paths = set()
    for directory in ("runtime", "platforms/android", "docker/android"):
        paths.update(p for p in (root / directory).rglob("*") if p.is_file())
    paths.update(game.directory.glob("cover.*"))
    if (art := cover(game)) is not None:
        paths.add(art)
    paths.update(game.directory.rglob("*.h"))
    paths.update(root / name for name in (
        "src/director64/android.py", "src/director64/android_packs.py",
        "src/director64/project.py",
        "src/director64/runtime_build.py", str(runtime_build.FONT),
        "tools/director/validate-package.c",
    ))
    digest = hashlib.sha256(json.dumps({
        "source": game.source["sha256"], "abis": abis,
        **game.image_identity,
        "profile": runtime_build.profile_entry(game),
        "launcher_title": launcher_title(game),
        "converter": source_digest(root),
        "validation": validation,
    }, sort_keys=True).encode())
    for path in sorted(paths):
        digest.update(path.relative_to(root).as_posix().encode() + b"\0")
        digest.update(bytes.fromhex(runtime_build.sha256(path)))
    return digest.hexdigest()


def verify_apk(game: GameSpec, *, validation: bool = False) -> Path:
    """Refuse a stale APK or an artifact left behind by a failed rebuild."""
    path = apk_path(game, validation=validation)
    try:
        receipt = json.loads(apk_receipt_path(game, validation=validation).read_text())
        inputs = (apk_input_digest(game, receipt["abis"], validation=True) if validation
                  else apk_input_digest(game, receipt["abis"]))
        valid = (
            receipt["source_sha256"] == game.source["sha256"]
            and all(receipt.get(key) == value
                    for key, value in game.image_identity.items())
            and receipt["inputs"] == inputs
            and bool(receipt.get("validation", False)) == validation
            and receipt["apk_sha256"] == runtime_build.sha256(path)
        )
    except (OSError, KeyError, ValueError, TypeError):
        valid = False
    if not valid:
        raise ValueError(f"{path}: missing or stale build receipt; rebuild this game's APK")
    return path


def build(game: GameSpec, jobs: int, abis: list[str], reconvert: bool,
          *, validation: bool = False) -> Path:
    # Both conversion and the readers that make the APK snapshot need this
    # lock: another --reconvert may replace converted/ at any point otherwise.
    with conversion(game):
        return _build(game, jobs, abis, reconvert, validation=validation)


def _build(game: GameSpec, jobs: int, abis: list[str], reconvert: bool,
           *, validation: bool = False) -> Path:
    root = game.root
    game.require_port()
    apk_receipt_path(game, validation=validation).unlink(missing_ok=True)
    identity = (apk_input_digest(game, abis, validation=True) if validation
                else apk_input_digest(game, abis))
    work = root / "build/android" / game.slug / game.source["id"]
    if validation:
        work = work / "validation"
    data = convert(game, force=reconvert)
    make = makefile(game, work, abis, validation=validation)

    # Assets: the game under game/, its profile, and the builtin font.
    assets = work / "assets"
    if assets.exists():
        shutil.rmtree(assets)
    (assets / "game").mkdir(parents=True)
    place(data / "game.d64p", assets / "game/game.d64p")
    packed = stage_packs(data, assets / "game")
    port = game.data["port"]
    title = ("Test: " if validation else "") + launcher_title(game)
    (assets / "game/profile.json").write_text(
        json.dumps(
            {
                "slug": game.slug,
                "title": title,
                "library": library(game),
                "director_version": port["director_version"],
                "source_sha256": game.source["sha256"],
                "validation": validation,
                "validation_build": identity if validation else "",
            },
            indent=2,
        )
        + "\n"
    )
    shutil.copyfile(root / runtime_build.FONT, assets / "monogram.ttf")
    (assets / "NOTICES.txt").write_text(
        runtime_build.notices(
            root, "Director64 Android TV player\n============================\n\n"
        )
    )
    res = work / "res"
    if res.exists():
        shutil.rmtree(res)
    artwork(game, res)
    revision = runtime_build.git_revision(root)
    version = revision["commit"][:12] + ("-dirty" if revision["dirty"] else "")
    manifest = ((root / "platforms/android/AndroidManifest.xml")
        .read_text()
        .replace("@TITLE@", escape(title, {'"': "&quot;"})))
    if validation:
        manifest = manifest.replace("<application", '<application android:debuggable="true" '
                                    'android:testOnly="true"', 1)
    (work / "AndroidManifest.xml").write_text(manifest)
    package = package_name(game, validation=validation)
    w = work.relative_to(root).as_posix()
    overlay = (
        f"$BUILD_TOOLS/aapt2 compile --dir {w}/res -o {w}/out/game-res.zip\n"
        if any(res.rglob("*.png"))
        else ""
    )
    run_container(
        root,
        f"""
$ANDROID_NDK/prebuilt/linux-x86_64/bin/make -s -j{jobs} -f {make.relative_to(root).as_posix()} all
rm -rf {w}/out && mkdir -p {w}/out/classes {w}/out/dex {w}/out/gen
$BUILD_TOOLS/aapt2 compile --dir platforms/android/res -o {w}/out/res.zip
{overlay}$BUILD_TOOLS/aapt2 link -o {w}/out/base.apk -I $ANDROID_JAR \\
  --manifest {w}/AndroidManifest.xml --rename-manifest-package {package} \\
  -A {w}/assets -0 .bin --java {w}/out/gen \\
  --min-sdk-version {MIN_SDK} --target-sdk-version {TARGET_SDK} \\
  --version-code {version_code()} --version-name {version} \\
  {w}/out/res.zip {f"-R {w}/out/game-res.zip" if overlay else ""}
javac -nowarn --release 11 -cp $ANDROID_JAR -d {w}/out/classes \\
  $(find platforms/android/java {w}/out/gen -name '*.java')
$BUILD_TOOLS/d8 --release --min-api {MIN_SDK} --lib $ANDROID_JAR --output {w}/out/dex \\
  $(find {w}/out/classes -name '*.class')
if [ ! -f /keystore/android.keystore ]; then
  keytool -genkeypair -keystore /keystore/android.keystore -alias director64 \\
    -keyalg RSA -keysize 3072 -validity 36500 -dname CN=Director64 \\
    -storepass {KEYSTORE_PASSWORD} -keypass {KEYSTORE_PASSWORD} >/dev/null
fi
""",
    )
    # The dex and native libraries join the linked resources and assets;
    # libraries stay stored and page-aligned so they load in place.
    unsigned = work / "out/unsigned.apk"
    shutil.move(work / "out/base.apk", unsigned)
    with zipfile.ZipFile(unsigned, "a", allowZip64=True) as apk:
        apk.write(work / "out/dex/classes.dex", "classes.dex", zipfile.ZIP_DEFLATED)
        for abi in abis:
            name = f"lib{library(game)}.so"
            apk.write(work / "lib" / abi / name, f"lib/{abi}/{name}", zipfile.ZIP_STORED)
    game.dist.mkdir(parents=True, exist_ok=True)
    apk = apk_path(game, validation=validation)
    out = apk.relative_to(root).as_posix()
    run_container(
        root,
        f"""
$BUILD_TOOLS/zipalign -P 16 -f 4 {w}/out/unsigned.apk {w}/out/aligned.apk
rm {w}/out/unsigned.apk
$BUILD_TOOLS/apksigner sign --ks /keystore/android.keystore --ks-pass pass:{KEYSTORE_PASSWORD} \\
  --out {out} {w}/out/aligned.apk
rm -f {w}/out/aligned.apk {out}.idsig
""",
    )
    current = (apk_input_digest(game, abis, validation=True) if validation
               else apk_input_digest(game, abis))
    if current != identity:
        raise ValueError("APK inputs changed during build; rebuild before installing")
    receipt = {
        "source_sha256": game.source["sha256"], "abis": abis, "inputs": identity,
        **game.image_identity,
        "apk_sha256": runtime_build.sha256(apk), "bytes": apk.stat().st_size,
        "asset_packs": packed,
        "validation": validation, "package": package,
        "conversion": json.loads((data / "manifest.json").read_text()),
    }
    apk_receipt_path(game, validation=validation).write_text(json.dumps(receipt, indent=2) + "\n")
    return apk


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="director64 android",
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    sub = parser.add_subparsers(dest="action", required=True)
    b = sub.add_parser("build", help="build the game's APK")
    b.add_argument("--game", required=True)
    b.add_argument("--source")
    b.add_argument("--jobs", type=int, default=os.cpu_count() or 4)
    b.add_argument(
        "--abi", action="append", choices=sorted(ABIS), help="only these ABIs (default: all)"
    )
    b.add_argument("--reconvert", action="store_true", help="convert the disc image again")
    b.add_argument("--validation", action="store_true",
                   help="build an isolated test-only APK with read-only state observations")
    i = sub.add_parser("install", help="adb install the game's APK")
    i.add_argument("--game", required=True)
    i.add_argument("--source")
    i.add_argument("--serial", help="adb device serial or host:port")
    i.add_argument("--validation", action="store_true", help="install the isolated test-only APK")
    args = parser.parse_args(argv)
    game = GameSpec.load(args.game, args.source)
    game.activate()
    if args.action == "build":
        print(build(game, args.jobs, args.abi or list(ABIS), args.reconvert,
                    validation=args.validation))
    elif args.action == "install":
        apk = verify_apk(game, validation=args.validation)
        serial = ["-s", args.serial] if args.serial else []
        subprocess.run(["adb", *serial, "install", "-r", *(["-t"] if args.validation else []),
                        apk], check=True)
    return 0

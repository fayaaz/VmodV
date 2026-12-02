//! Guards for the pacstall repository under `pacstall/`.
//!
//! VmodV is published as a pacstall repository so Ubuntu/Debian users can add
//! it once and install with `pacstall -I vmodv`:
//!
//! ```text
//! sudo pacstall -A https://github.com/fayaaz/VmodV/tree/main/pacstall
//! sudo pacstall -I vmodv
//! ```
//!
//! Pacstall reads `<repo>/packagelist` and downloads each recipe from
//! `<repo>/packages/<name>/<name>.pacscript`, so the repository layout is a
//! contract, not a convention. On amd64 the VmodV recipe installs the Ubuntu
//! release `.deb` through pacstall's native deb handling (apt resolves the
//! upstream dependency list). The release publishes no arm64 `.deb`, so arm64
//! installs the release AppImage under `/opt/vmodv`.
//!
//! The recipe pins one release and its asset checksums. `pkgver` and the two
//! `sha256sums_*` values are the only version literals in the tree; they are
//! regenerated with `tools/pacstall-bump.sh` after a release. These guards keep
//! the layout, the release URLs and the bump tool honest without needing the
//! network or a release checkout.
//!
//! Run with:
//!
//! ```text
//! make engine-test ARGS="-p modv-app --test pacstall_repo -- --test-threads=1"
//! ```

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const REPO_URL: &str = "https://github.com/fayaaz/VmodV/tree/main/pacstall";

fn repo_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.canonicalize().unwrap_or(root)
}

fn pacscript_path(root: &Path) -> PathBuf {
    root.join("pacstall/packages/vmodv/vmodv.pacscript")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

/// Source the pacscript in bash and print the metadata pacstall itself sees.
/// Sourcing (rather than regex-parsing) keeps quoting and `${pkgver}`
/// interpolation honest; the recipe only defines variables and a `package()`
/// function, so nothing runs.
fn pacscript_metadata(path: &Path) -> String {
    let program = r#"
set -eu
source "$1"
printf 'pkgname=%s\n' "${pkgname:-}"
printf 'pkgver=%s\n' "${pkgver:-}"
printf 'url=%s\n' "${url:-}"
printf 'arch=%s\n' "${arch[*]:-}"
printf 'depends=%s\n' "${depends[*]:-}"
printf 'recommends=%s\n' "${recommends[*]:-}"
printf 'source_amd64=%s\n' "${source_amd64[*]:-}"
printf 'source_arm64=%s\n' "${source_arm64[*]:-}"
printf 'sha256sums_amd64=%s\n' "${sha256sums_amd64[*]:-}"
printf 'sha256sums_arm64=%s\n' "${sha256sums_arm64[*]:-}"
"#;
    let output = Command::new("bash")
        .arg("-c")
        .arg(program)
        .arg("pacscript")
        .arg(path)
        .output()
        .expect("bash is available");
    assert!(
        output.status.success(),
        "sourcing {} failed:\n{}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("pacscript metadata is UTF-8")
}

fn metadata_value<'a>(metadata: &'a str, key: &str) -> &'a str {
    metadata
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("pacscript has no `{key}` metadata:\n{metadata}"))
}

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock is after the epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{prefix}-{unique}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temporary directory");
    dir
}

fn sha256(path: &Path) -> String {
    let output = Command::new("sha256sum")
        .arg(path)
        .output()
        .expect("sha256sum is available");
    assert!(
        output.status.success(),
        "sha256sum failed for {}",
        path.display()
    );
    String::from_utf8(output.stdout)
        .expect("sha256sum output is UTF-8")
        .split_whitespace()
        .next()
        .expect("sha256sum prints a digest")
        .to_owned()
}

#[test]
fn packagelist_lists_vmodv_and_every_entry_has_a_pacscript() {
    let root = repo_root();
    let packagelist = read(&root.join("pacstall/packagelist"));
    let names: Vec<&str> = packagelist
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();

    assert!(
        names.contains(&"vmodv"),
        "pacstall/packagelist must list `vmodv`; got:\n{packagelist}"
    );
    for name in names {
        let recipe = root.join(format!("pacstall/packages/{name}/{name}.pacscript"));
        assert!(
            recipe.is_file(),
            "pacstall repository layout requires {} for the `{name}` entry",
            recipe.display()
        );
    }
}

#[test]
fn vmodv_pacscript_targets_the_release_artifacts() {
    let path = pacscript_path(&repo_root());
    let metadata = pacscript_metadata(&path);
    let version = metadata_value(&metadata, "pkgver");

    assert_eq!(metadata_value(&metadata, "pkgname"), "vmodv");
    assert_eq!(
        metadata_value(&metadata, "url"),
        "https://github.com/fayaaz/VmodV"
    );
    assert!(
        version.split('.').count() == 3
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
        "pkgver must be a plain X.Y.Z release version; got {version:?}"
    );

    let arch = metadata_value(&metadata, "arch");
    assert!(
        arch.split_whitespace().any(|a| a == "amd64"),
        "the recipe must support amd64; got arch={arch:?}"
    );
    assert!(
        arch.split_whitespace().any(|a| a == "arm64"),
        "the recipe must support arm64 (the release publishes an aarch64 AppImage); got arch={arch:?}"
    );

    let expected_base =
        format!("https://github.com/fayaaz/VmodV/releases/download/v{version}/VmodV-{version}");
    let source_amd64 = metadata_value(&metadata, "source_amd64");
    let source_arm64 = metadata_value(&metadata, "source_arm64");
    assert_eq!(
        source_amd64,
        format!("{expected_base}-amd64-ubuntu24.04.deb"),
        "amd64 must install the Ubuntu .deb the release publishes"
    );
    assert_eq!(
        source_arm64,
        format!("{expected_base}-aarch64.AppImage"),
        "arm64 must install the aarch64 release AppImage (there is no arm64 .deb)"
    );

    for (key, source) in [
        ("sha256sums_amd64", source_amd64),
        ("sha256sums_arm64", source_arm64),
    ] {
        let sums: Vec<&str> = metadata_value(&metadata, key).split_whitespace().collect();
        let name = source.rsplit('/').next().unwrap_or(source);
        assert_eq!(
            sums.len(),
            1,
            "{key} must contain exactly one checksum for {name}; got {sums:?}"
        );
        assert!(
            sums[0].len() == 64 && sums[0].bytes().all(|b| b.is_ascii_hexdigit()),
            "{key} must be a SHA-256 digest for {name}; got {:?}",
            sums[0]
        );
    }
}

#[test]
fn vmodv_pacscript_installs_the_appimage_under_opt() {
    let text = read(&pacscript_path(&repo_root()));

    assert!(
        text.contains("--appimage-extract"),
        "the recipe must extract the release AppImage during package()"
    );
    assert!(
        text.contains("${pkgdir}/opt/vmodv"),
        "the AppImage payload must live under /opt/vmodv"
    );
    assert!(
        text.contains("vmodv.desktop") && text.contains("hicolor/512x512/apps/vmodv.png"),
        "the recipe must install the desktop entry and icon the AppImage ships"
    );
    assert!(
        text.contains("${pkgdir}/usr/bin/modv") && text.contains("${pkgdir}/usr/bin/vmodv"),
        "the recipe must expose both the `modv` launcher and the `vmodv` compat name"
    );

    let syntax = Command::new("bash")
        .arg("-n")
        .arg(pacscript_path(&repo_root()))
        .output()
        .expect("bash is available");
    assert!(
        syntax.status.success(),
        "the pacscript must be valid bash:\n{}",
        String::from_utf8_lossy(&syntax.stderr)
    );
}

#[test]
fn arm64_package_function_installs_the_extracted_appimage() {
    let root = repo_root();
    let recipe = pacscript_path(&root);
    let version = metadata_value(&pacscript_metadata(&recipe), "pkgver").to_owned();

    let temp = unique_temp_dir("vmodv-pacstall-package");
    let srcdir = temp.join("src");
    let pkgdir = temp.join("pkg");
    fs::create_dir_all(&srcdir).expect("create source fixture dir");

    // A stand-in for the release AppImage: the recipe only relies on the
    // runtime's `--appimage-extract` contract, not on the payload contents.
    let appimage = srcdir.join(format!("VmodV-{version}-aarch64.AppImage"));
    fs::write(
        &appimage,
        "#!/bin/sh\nset -eu\n[ \"$1\" = \"--appimage-extract\" ]\n\
         mkdir -p squashfs-root/usr/bin \\\n\
         squashfs-root/usr/share/applications \\\n\
         squashfs-root/usr/share/icons/hicolor/512x512/apps\n\
         printf '#!/bin/sh\\nexit 0\\n' > squashfs-root/AppRun\n\
         chmod 0755 squashfs-root/AppRun\n\
         printf '[Desktop Entry]\\nExec=modv\\n' > squashfs-root/vmodv.desktop\n\
         printf 'png' > squashfs-root/vmodv.png\n",
    )
    .expect("write AppImage fixture");
    let mut permissions = fs::metadata(&appimage)
        .expect("stat AppImage fixture")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&appimage, permissions).expect("make AppImage fixture executable");

    let program = r#"
set -eu
source "$1"
fancy_message() { printf '%s\n' "$*" >&2; }
srcdir="$2"
pkgdir="$3"
CARCH=arm64
package
"#;
    let output = Command::new("bash")
        .arg("-c")
        .arg(program)
        .arg("pacscript")
        .arg(&recipe)
        .arg(&srcdir)
        .arg(&pkgdir)
        .output()
        .expect("bash is available");
    assert!(
        output.status.success(),
        "the arm64 package() failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(
        pkgdir.join("opt/vmodv/AppRun").is_file(),
        "package() must install the extracted AppDir under /opt/vmodv"
    );
    assert!(
        pkgdir.join("opt/vmodv/usr/bin").is_dir(),
        "package() must copy the AppImage's usr/ tree"
    );
    let launcher = pkgdir.join("usr/bin/modv");
    assert!(
        read(&launcher).contains("exec /opt/vmodv/AppRun"),
        "the launcher must exec the installed AppRun"
    );
    assert!(
        fs::metadata(&launcher)
            .expect("stat launcher")
            .permissions()
            .mode()
            & 0o111
            != 0,
        "the launcher must be executable"
    );
    assert_eq!(
        fs::read_link(pkgdir.join("usr/bin/vmodv")).expect("vmodv compat symlink"),
        Path::new("modv"),
        "`vmodv` must point at the `modv` launcher"
    );
    assert!(
        pkgdir
            .join("usr/share/applications/vmodv.desktop")
            .is_file(),
        "package() must install the desktop entry"
    );
    assert!(
        pkgdir
            .join("usr/share/icons/hicolor/512x512/apps/vmodv.png")
            .is_file(),
        "package() must install the icon"
    );

    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn readme_documents_adding_the_repository_and_installing_vmodv() {
    let readme = read(&repo_root().join("README.md"));
    assert!(
        readme.contains(REPO_URL),
        "README.md must name the pacstall repository URL:\n{REPO_URL}"
    );
    assert!(
        readme.contains("pacstall -A"),
        "README.md must show how to add the pacstall repository"
    );
    assert!(
        readme.contains("pacstall -I vmodv"),
        "README.md must show `pacstall -I vmodv`"
    );
}

#[test]
fn bump_tool_regenerates_the_pinned_pacscript_from_release_assets() {
    let root = repo_root();
    let tool = root.join("tools/pacstall-bump.sh");
    assert!(
        tool.is_file(),
        "tools/pacstall-bump.sh must regenerate the pinned pacscript"
    );

    let assets = unique_temp_dir("vmodv-pacstall-bump");
    let deb = assets.join("VmodV-9.9.9-amd64-ubuntu24.04.deb");
    let arm = assets.join("VmodV-9.9.9-aarch64.AppImage");
    fs::write(&deb, b"amd64 fixture").expect("write amd64 fixture");
    fs::write(&arm, b"aarch64 fixture").expect("write aarch64 fixture");
    let deb_sum = sha256(&deb);
    let arm_sum = sha256(&arm);

    let output = Command::new("bash")
        .arg(&tool)
        .arg("--version")
        .arg("9.9.9")
        .arg("--asset-dir")
        .arg(&assets)
        .arg("--stdout")
        .current_dir(&root)
        .output()
        .expect("bash runs the bump tool");

    assert!(
        output.status.success(),
        "tools/pacstall-bump.sh failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let generated = String::from_utf8(output.stdout).expect("generated pacscript is UTF-8");
    let generated_path = assets.join("generated.pacscript");
    fs::write(&generated_path, &generated).expect("write generated pacscript");
    let metadata = pacscript_metadata(&generated_path);
    let _ = fs::remove_dir_all(&assets);

    assert_eq!(metadata_value(&metadata, "pkgver"), "9.9.9");
    assert_eq!(
        metadata_value(&metadata, "source_amd64"),
        "https://github.com/fayaaz/VmodV/releases/download/v9.9.9/VmodV-9.9.9-amd64-ubuntu24.04.deb"
    );
    assert_eq!(
        metadata_value(&metadata, "source_arm64"),
        "https://github.com/fayaaz/VmodV/releases/download/v9.9.9/VmodV-9.9.9-aarch64.AppImage"
    );
    assert_eq!(metadata_value(&metadata, "sha256sums_amd64"), deb_sum);
    assert_eq!(metadata_value(&metadata, "sha256sums_arm64"), arm_sum);
    let committed_path = pacscript_path(&root);
    let committed = read(&committed_path);
    let committed_meta = pacscript_metadata(&committed_path);
    let expected = committed
        .replace(metadata_value(&committed_meta, "pkgver"), "9.9.9")
        .replace(
            metadata_value(&committed_meta, "sha256sums_amd64"),
            &deb_sum,
        )
        .replace(
            metadata_value(&committed_meta, "sha256sums_arm64"),
            &arm_sum,
        );
    assert_eq!(
        generated, expected,
        "the committed pacscript must be the bump tool's output, not a hand-edited copy"
    );
}

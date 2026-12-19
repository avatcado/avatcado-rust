"""Install the actual packaged crate and exercise it in a temporary Cargo project."""

import argparse
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

import tomllib
from broker import exercise

from api import verify as verify_api

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]
NAME = "avatcado-" + PACKAGE["version"]
FIXTURE = ROOT / "tests/fixtures/contract-v1.json"


def check_tests(text, no_default=False):
    if re.search(r"^test .* \.\.\. ignored", text, re.M):
        raise RuntimeError("Required tests were ignored")
    done = set(re.findall(r"^test (.*?) \.\.\. ok$", text, re.M))
    cases = json.loads(FIXTURE.read_bytes())["cases"]
    required = {"case_" + sample["id"].replace("-", "_") for sample in cases}
    if len(required) != 53:
        raise RuntimeError("Incomplete fixture")
    if no_default:
        required.add("no_default_features_requires_a_transport")
    required.update(
        {
            "all_operations_and_callbacks",
            "negative_is_a_completed_check",
            "invalid_input_and_unavailable_are_distinct",
            "raw_bytes_and_both_header_families",
            "invalid_callbacks_are_rejected_without_leaking_input",
            "historical_batch_metadata_and_future_events",
            "eligible_retries_keep_the_same_trace",
            "dropping_a_call_drops_the_active_exchange",
            "overall_deadline_includes_transport_and_backoff",
            "dropping_the_future_during_retry_after_stops_a_second_dispatch",
            "mock_is_isolated_and_thread_safe",
            "no_retries_after_uncertain_writes",
            "options_remain_absent_or_explicit_on_every_vat_method",
            "structured_burst_refusal_can_retry_a_write",
            "malformed_responses_are_never_negative_answers",
            "invalid_destinations_and_parameters_stop_before_dispatch",
            "signed_callbacks_require_usable_evidence",
            "malformed_burst_refusals_never_repeat_submissions",
            "ambiguous_retry_after_never_repeats_a_request",
            "api_links_and_codes_are_safe_to_expose",
            "contradictory_provenance_never_confirms_registration",
            "ambiguous_success_and_wrong_list_size_are_invalid",
            "batches_must_account_for_each_input_and_report_real_job_ids",
            "verify_webhook_management_confirmations_and_cursor_evidence",
        }
    )
    if required - done:
        raise RuntimeError("Missing tests: " + ", ".join(sorted(required - done)))
    if len([item for item in done if "README.md" in item]) < 3:
        raise RuntimeError("Missing executable documentation")


def check_locks(root, consumer):
    def dependencies(packages):
        locked = {}
        for package in packages:
            if (
                package["name"] in ("avatcado", "avatcado-consumer")
                and "source" not in package
            ):
                continue
            if (
                package.get("source")
                != "registry+https://github.com/rust-lang/crates.io-index"
                or not re.fullmatch("[a-f0-9]{64}", package.get("checksum", ""))
            ):
                raise RuntimeError("Dependency source or checksum is missing")
            locked[(package["name"], package["version"])] = package["checksum"]
        return locked

    if dependencies(root) != dependencies(consumer):
        raise RuntimeError("Consumer dependencies differ from the crate lockfile")


def extract(archive, destination, digest=None):
    required = {
        "README.md",
        "Cargo.toml",
        "Cargo.toml.orig",
        "Cargo.lock",
        "CHANGELOG.md",
        "LICENSE",
        "examples/checkout.rs",
    }
    required.update(
        file.relative_to(ROOT).as_posix() for file in (ROOT / "src").glob("*.rs")
    )
    seen = set()
    data = archive.read_bytes()
    if digest is not None and hashlib.sha256(data).hexdigest() != digest:
        raise RuntimeError("Candidate digest does not match")
    destination.mkdir(parents=True)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as crate:
        for item in crate:
            name = item.name.removeprefix(NAME + "/")
            if (
                not item.isfile()
                or name == item.name
                or name in seen
                or name not in required | {".cargo_vcs_info.json"}
                or item.size > 2 * 1024 * 1024
            ):
                raise RuntimeError("Unexpected archive member")
            seen.add(name)
            with crate.extractfile(item) as source:
                data = source.read()
            if name not in {"Cargo.toml", ".cargo_vcs_info.json"}:
                path = ROOT / ("Cargo.toml" if name == "Cargo.toml.orig" else name)
                if data != path.read_bytes():
                    raise RuntimeError("Stale crate member")
            output = destination / name
            output.parent.mkdir(exist_ok=True, parents=True)
            with output.open("xb") as file:
                file.write(data)
    if required - seen:
        raise RuntimeError("Missing package files")
    metadata = tomllib.loads((destination / "Cargo.toml").read_text())
    package = metadata["package"]
    if (
        package["name"] != "avatcado"
        or package["version"] != PACKAGE["version"]
        or package["license"] != "MIT"
        or package["authors"] != ["Remco de Jongh"]
        or package.get("build") is not False
    ):
        raise RuntimeError("Unexpected crate metadata")
    if any("path" in dep or "git" in dep for dep in metadata["dependencies"].values()):
        raise RuntimeError("Unexpected dependency source")


def stage_runner(candidate, app):
    app.mkdir()
    for filename in ["Cargo.toml", "Cargo.lock"]:
        shutil.copyfile(ROOT / "scripts/runner" / filename, app / filename)
    check_locks(
        tomllib.loads((candidate / "Cargo.lock").read_text())["package"],
        tomllib.loads((app / "Cargo.lock").read_text())["package"],
    )
    source = app / "src"
    source.mkdir()
    shutil.copyfile(candidate / "examples/checkout.rs", source / "checkout.rs")
    shutil.copyfile(ROOT / "tests/common/mod.rs", source / "common.rs")
    for filename in ["gateway.rs", "transport.rs"]:
        shutil.copyfile(ROOT / "scripts" / filename, source / filename)


def stage(archive, digest, directory):
    if directory.exists() or directory.is_symlink():
        raise RuntimeError("A fresh output directory is required")
    candidate, app = directory / "avatcado", directory / "runner"
    extract(archive, candidate, digest)
    stage_runner(candidate, app)
    return candidate, app


def run():
    parser = argparse.ArgumentParser()
    parser.add_argument("--offline", action="store_true")
    parser.add_argument(
        "--allow-dirty", action="store_true", help="Local experiments only"
    )
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("AVATCADO_", "CARGO_REGISTRY_TOKEN"))
    }
    env["RUSTDOCFLAGS"] = "-Dwarnings"
    env["CARGO_TARGET_DIR"] = str(ROOT / "target")
    if args.offline:
        env["CARGO_NET_OFFLINE"] = "true"

    def cargo(*argv, cwd=ROOT, capture=False):
        result = subprocess.run(
            ["cargo", *argv],
            cwd=cwd,
            check=True,
            env=env,
            text=True,
            stdout=subprocess.PIPE if capture else None,
        )
        return result.stdout

    cargo("fmt", "--all", "--", "--check")
    subprocess.run(
        [
            "rustfmt",
            "--check",
            "--edition",
            "2024",
            "scripts/gateway.rs",
            "scripts/transport.rs",
            "--config",
            "skip_children=true",
        ],
        env=env,
        cwd=ROOT,
        check=True,
    )
    for mode in ["--all-features", "--no-default-features"]:
        cargo("clippy", "--locked", "--all-targets", mode, "--", "-D", "warnings")
        output = cargo("test", "--locked", mode, capture=True)
        print(output, flush=True)
        check_tests(output, no_default=mode == "--no-default-features")
    cargo("doc", "--locked", "--all-features", "--no-deps")
    verify_api(ROOT / "target/doc/avatcado")
    cargo("package", "--locked", *(["--allow-dirty"] if args.allow_dirty else []))
    archive = ROOT / "target/package" / (NAME + ".crate")
    before = hashlib.sha256(archive.read_bytes()).hexdigest()
    with tempfile.TemporaryDirectory(prefix="rust-consumer-") as directory:
        work = Path(directory)
        candidate, app = stage(archive, before, work / "installed")
        env["CARGO_TARGET_DIR"] = str(work / "target")
        cargo("test", "--doc", "--locked", cwd=candidate)
        cargo("build", "--locked", "--bins", cwd=app)
        binaries = work / "target/debug"

        def checkout():
            output = subprocess.check_output(
                [binaries / "checkout"], cwd=work, env={}, text=True
            )
            if output.strip().splitlines() != [
                "verified",
                "negative",
                "edit number",
                "try later",
            ]:
                raise RuntimeError("Unexpected checkout outcomes")

        checkout()
        exercise(work, binaries, FIXTURE)
        cargo(
            "build", "--locked", "--no-default-features", "--bin", "checkout", cwd=app
        )
        checkout()
    data = archive.read_bytes()
    if hashlib.sha256(data).hexdigest() != before:
        raise RuntimeError("Candidate changed during verification")
    print(
        "Both installed feature modes, checkout, gateway, cancellation and redirect checks passed"
    )
    print(archive.name, before)
    if args.out:
        args.out.mkdir(exist_ok=True, parents=True)
        with (args.out / archive.name).open("xb") as target:
            target.write(data)


if __name__ == "__main__":
    run()

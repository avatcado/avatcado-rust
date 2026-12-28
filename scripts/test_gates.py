import io
import tarfile
import tempfile
import unittest
from pathlib import Path

from verify import check_locks, check_tests, extract, stage

from api import check_api, public_signatures


class SafetyTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)

    def test_refresh_runner_lock(self):
        import tomllib
        from sync_runner import refresh, ROOT

        root = (ROOT / "Cargo.lock").read_text()
        runner = (ROOT / "scripts/runner/Cargo.lock").read_text()
        self.assertEqual(refresh(root, runner), runner)
        for name in ("tokio", "uuid"):
            with self.subTest(name=name):
                current = next(p for p in tomllib.loads(root)["package"] if p["name"] == name)
                old = 'name = "' + name + '"\nversion = "' + current["version"] + '"'
                updated = root.replace(old, 'name = "' + name + '"\nversion = "1.999.0"')
                updated = updated.replace(current["checksum"], "a" * 64)
                pkgs = tomllib.loads(updated)["package"]
                with self.assertRaises(RuntimeError):
                    check_locks(pkgs, tomllib.loads(runner)["package"])
                result = refresh(updated, runner)
                check_locks(pkgs, tomllib.loads(result)["package"])
                self.assertEqual(refresh(updated, result), result)
        with self.assertRaises(ValueError):
            refresh(root, root)
        with self.assertRaises(ValueError):
            refresh(runner, runner)

    def test_missing_contract(self):
        with self.assertRaises(RuntimeError):
            check_tests("test completed ... ok\n")

    def test_mandatory_response_groups(self):
        for name in (
            "signed_callbacks_require_usable_evidence",
            "ambiguous_retry_after_never_repeats_a_request",
            "contradictory_provenance_never_confirms_registration",
        ):
            with self.subTest(name=name), self.assertRaisesRegex(RuntimeError, name):
                check_tests("test completed ... ok\n")

    def test_skipped_test(self):
        with self.assertRaisesRegex(RuntimeError, "ignored"):
            check_tests("test case_valid ... ignored\n")

    def test_unexpected_member(self):
        source = self.root / "avatcado-0.1.0.crate"
        with tarfile.open(source, "w:gz") as archive:
            item = tarfile.TarInfo("avatcado-0.1.0/.build/README.md")
            item.size = 3
            archive.addfile(item, io.BytesIO(b"bad"))
        with self.assertRaises(RuntimeError):
            extract(source, self.root / "module")

    def test_corrupted_artifact(self):
        source = self.root / "broken.crate"
        source.write_bytes(b"damaged")
        with self.assertRaises(tarfile.ReadError):
            extract(source, self.root / "module")

    def test_incompatible_api(self):
        with self.assertRaises(RuntimeError):
            check_api("pub struct Client", "pub struct RenamedClient")

    def test_digest_mismatch_stops_before_extraction(self):
        source = self.root / "artifact.crate"
        source.write_bytes(b"unexpected archive")
        with self.assertRaisesRegex(RuntimeError, "digest"):
            stage(source, "b" * 64, self.root / "work")
        self.assertFalse((self.root / "work").exists())

    def test_runner_and_crate_dependencies_cannot_drift(self):
        registry = "registry+https://github.com/rust-lang/crates.io-index"
        package = {
            "source": registry,
            "name": "serde",
            "version": "1",
            "checksum": "a" * 64,
        }
        check_locks([package], [package])
        for field in ("version", "checksum", "source"):
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                check_locks([package], [dict(package, **{field: "bad"})])

    def test_api_keeps_method_receivers_and_filters_unrelated_impls(self):
        declarations = [
            "impl Request&lt;Vat&gt;",
            "pub fn cache(self) -&gt; Self",
            "impl Request&lt;Eori&gt;",
            "pub fn cache(self) -&gt; Self",
            "impl&lt;T&gt; ToOwned for Twhere T: Clone,",
            "impl Freeze for Error",
            "impl Error for Error",
        ]
        self.assertEqual(
            list(public_signatures(declarations)),
            [
                "impl Request<Vat>",
                "impl Request<Vat> | pub fn cache(self) -> Self",
                "impl Request<Eori>",
                "impl Request<Eori> | pub fn cache(self) -> Self",
                "impl Error for Error",
            ],
        )


if __name__ == "__main__":
    unittest.main()

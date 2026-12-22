"""Synthetic MP-CI-100K-01 regression matrix; no network and no owner corpus."""
import copy
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import mp10c_ci_gate as gate


def raw_receipt(tier=100000):
    return {
        "schema": "mind-place-mp10c-document-scale/v1",
        "fixture": "synthetic-only", "mode": "real-approved-root-index",
        "platform": "windows", "target_files": tier,
        "indexed_files": tier, "extracted_chunks": tier * 10,
        "approved_roots": (tier + 9999) // 10000,
        "production_files_per_root_cap": 10000,
        "raw_bytes_unchanged": True, "sqlite_and_fts_integrity": "pass",
        "fixture_sha256": "c" * 64,
    }


def git(root, *args):
    return subprocess.check_output(["git", *args], cwd=root, stderr=subprocess.DEVNULL)


class FingerprintTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        git(self.root, "init", "-q")
        self.write("crates/index-core/src/documents.rs", "original")
        self.write("Cargo.lock", "dependency-A")
        self.write(".github/workflows/mp-10c-scale.yml", "jobs:\n  document-smoke:\n    runs-on: windows-latest\n    steps:\n      - run: cargo test smoke\n  document-scale:\n    runs-on: windows-latest\n    steps:\n      - run: cargo test full\n  provenance:\n    runs-on: ubuntu-latest\n")
        self.write(".github/workflows/ci.yml", "timeout 30")
        self.write("docs/history.md", "docs")
        git(self.root, "add", ".")

    def write(self, path, content):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(content)
        git(self.root, "add", "-A")

    def fp(self):
        return gate.fingerprint(str(self.root))

    def test_unrelated_ci_timeout_and_docs_do_not_requalify(self):
        before = self.fp()
        self.write(".github/workflows/ci.yml", "timeout 120")
        self.write("docs/history.md", "completely rewritten")
        self.assertEqual(before, self.fp())

    def test_relevant_index_scanner_object_authority_test_and_dependency_force(self):
        for path in (
            "crates/index-core/src/documents.rs",
            "crates/state-core/src/document_scanner.rs",
            "crates/document-core/src/lib.rs",
            "crates/security-core/src/lib.rs",
            "crates/state-core/src/cipher.rs",
            "crates/index-core/tests/document_scale_qualification.rs",
            "Cargo.lock", "Cargo.toml", ".cargo/config.toml",
            "rust-toolchain.toml",
        ):
            with self.subTest(path=path):
                before = self.fp()
                self.write(path, (self.root.joinpath(path).read_text() if self.root.joinpath(path).exists() else "") + "!")
                self.assertNotEqual(before, self.fp())

    def test_native_candidate_identity_environment_does_not_reindex(self):
        workflow = self.root.joinpath(".github/workflows/mp-10c-scale.yml").read_text()
        workflow = workflow.replace(
            "  document-scale:\n    runs-on: windows-latest\n",
            "  document-scale:\n    runs-on: windows-latest\n    env:\n      CARGO_INCREMENTAL: '0'\n")
        self.write(".github/workflows/mp-10c-scale.yml", workflow)
        before = self.fp()
        workflow = workflow.replace(
            "      CARGO_INCREMENTAL: '0'\n",
            "      CARGO_INCREMENTAL: '0'\n"
            "      PR_HEAD_REPOSITORY: owner/repo\n"
            "      PR_BASE_SHA: " + "b"*40 + "\n"
            "      NATIVE_CONTRACT_FINGERPRINT: " + "c"*64 + "\n")
        self.write(".github/workflows/mp-10c-scale.yml", workflow)
        self.assertEqual(before, self.fp())


    def test_metadata_text_inside_scale_execution_command_is_not_excluded(self):
        workflow = self.root.joinpath(".github/workflows/mp-10c-scale.yml").read_text()
        workflow = workflow.replace(
            "      - run: cargo test full\n",
            "      - run: |\n          echo PR_HEAD_REPOSITORY: original/repo\n")
        self.write(".github/workflows/mp-10c-scale.yml", workflow)
        before = self.fp()
        workflow = self.root.joinpath(".github/workflows/mp-10c-scale.yml").read_text()
        self.write(".github/workflows/mp-10c-scale.yml", workflow.replace(
            "PR_HEAD_REPOSITORY: original/repo",
            "PR_HEAD_REPOSITORY: changed/repo"))
        self.assertNotEqual(before, self.fp())

    def test_immutable_workload_v3_fixture_keeps_the_encoding_stable(self):
        # Immutable synthetic inputs keep the v3 encoding stable without
        # rejecting legitimate changes to the repository under qualification.
        scale = (
            b"jobs:\n  document-smoke:\n    runs-on: windows-latest\n"
            b"    steps:\n      - run: cargo test smoke\n"
            b"  document-scale:\n    name: Windows approved documents / 100000 files\n"
            b"    runs-on: windows-latest\n    steps:\n      - run: cargo test full\n"
            b"  provenance:\n    name: Source-bound 100K provenance (no indexing)\n"
            b"    runs-on: ubuntu-latest\n"
        )
        entries = [
            (b"100644", b"e" * 40, b"Cargo.lock"),
            (b"100644", b"f" * 40, b".github/workflows/mp-10c-scale.yml"),
        ]
        original = gate.fingerprint_entries(entries, scale_workflow=scale)
        self.assertEqual(
            original, "c911f21942073fb3a9cc8578dc588a66a7928c4518cd6180cb3434f33a2a70c7")
        entries[0] = (b"100644", b"d" * 40, b"Cargo.lock")
        self.assertNotEqual(original, gate.fingerprint_entries(entries, scale_workflow=scale))
        self.assertTrue(gate.decision("pull_request", "auto", None)[0])

    def test_validator_only_and_coordination_only_edits_do_not_reindex(self):
        before = self.fp()
        self.write("scripts/mp10c_ci_gate.py", "new strict parser")
        self.write("scripts/tests/test_mp10c_ci_gate.py", "new tests")
        self.write("scripts/mp10c_prerequisite_wait.py", "bounded wait")
        self.write("scripts/mp10c_native_contract.py", "native-only verifier")
        self.write("scripts/tests/test_mp10c_native_contract.py", "native contract tests")
        text = self.root.joinpath(".github/workflows/mp-10c-scale.yml").read_text()
        self.write(".github/workflows/mp-10c-scale.yml", text.replace(
            "  document-scale:", "  coordinator:\n    runs-on: ubuntu-latest\n  document-scale:"))
        self.assertEqual(before, self.fp())
        self.write(".github/workflows/mp-10c-scale.yml",
                   self.root.joinpath(".github/workflows/mp-10c-scale.yml").read_text().replace(
                       "cargo test full", "cargo test different"))
        self.assertNotEqual(before, self.fp())

    def test_ui_extension_npm_and_other_crates_do_not_requalify(self):
        before = self.fp()
        for path in ("src/styles/app.css", "src/i18n/id.ts", "package.json", "package-lock.json",
                     "extension/manifest.json", "src-tauri/src/main.rs", "test/reader.test.mjs",
                     "crates/capture-host/src/main.rs", "crates/integration-core/src/lib.rs",
                     ".github/workflows/windows-product.yml", "crates/index-core-notes.md"):
            with self.subTest(path=path):
                self.write(path, "changed")
                self.assertEqual(before, self.fp())

    def test_every_listed_input_requalifies(self):
        for path in ("crates/archive-core/src/store.rs", "crates/state-core/src/schema_v1.sql",
                     "extension/public-key.txt", "src-tauri/Cargo.toml",
                     "crates/capture-host/Cargo.toml", "rust-toolchain", ".cargo/config.toml",
                     ".gitattributes"):
            with self.subTest(path=path):
                before = self.fp()
                self.write(path, "changed")
                self.assertNotEqual(before, self.fp())

    def test_smoke_and_scale_contract_changes_requalify(self):
        for old in ("cargo test smoke", "cargo test full"):
            with self.subTest(old=old):
                before = self.fp()
                path = ".github/workflows/mp-10c-scale.yml"
                self.write(path, self.root.joinpath(path).read_text().replace(old, old + " --changed"))
                self.assertNotEqual(before, self.fp())

    def test_deletion_of_dependency_forces(self):
        before = self.fp()
        (self.root / "Cargo.lock").unlink()
        git(self.root, "add", "-A")
        self.assertNotEqual(before, self.fp())

    def test_reverted_relevant_change_has_same_effective_fingerprint(self):
        before = self.fp()
        self.write("Cargo.lock", "temporary")
        self.assertNotEqual(before, self.fp())
        self.write("Cargo.lock", "dependency-A")
        self.assertEqual(before, self.fp())


class CompilerInputTests(unittest.TestCase):
    """Synthetic rustc dep-info files; the real ones are checked in the smoke job."""
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name) / "work space"
        self.target = self.root / "target"
        (self.target / "release/deps").mkdir(parents=True)
        self.sources = sorted(gate.COMPILER_ANCHORS)
        self.tracked = set(self.sources)

    def dep(self, name, sources, folder="release/deps"):
        path = self.target / folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        escaped = [s.replace(" ", "\\ ") for s in sources]
        path.write_text("out.rlib: " + " ".join(escaped) + "\n\n"
                        + "".join(s + ":\n" for s in escaped)
                        + "\n# env-dep:CARGO_MANIFEST_DIR=crates:\n")

    def check(self):
        inputs = gate.compiler_inputs(self.target, self.root)
        gate.check_compiler_inputs(inputs, self.tracked)
        return inputs

    def test_listed_inputs_pass_with_windows_separators_and_relative_includes(self):
        windows = [s.replace("/", "\\") for s in self.sources if not s.startswith("extension")]
        self.dep("mind.d", windows + ["crates\\archive-core\\src\\../../../extension/public-key.txt"])
        self.assertEqual(self.check(), set(self.sources))

    def test_registry_and_generated_files_are_not_repository_inputs(self):
        outside = Path(self.tmp.name) / "registry/serde/src/lib.rs"
        generated = self.target / "release/build/serde-1/out/private.rs"
        self.dep("mind.d", self.sources + [str(outside), str(generated)])
        self.dep("build_script.d", [str(outside)], "release/build/serde-1")
        self.assertEqual(self.check(), set(self.sources))

    def test_unlisted_compiler_input_fails_the_gate(self):
        for path in ("test/vectors/new.json", "crates/integration-core/src/lib.rs", "src/copy file.ts"):
            with self.subTest(path=path):
                self.tracked.add(path)
                self.dep("mind.d", self.sources + [path])
                with self.assertRaisesRegex(ValueError, "missing from the workload input list"):
                    self.check()

    def test_untracked_compiler_input_fails_the_gate(self):
        self.dep("mind.d", self.sources + ["crates/state-core/src/untracked.rs"])
        with self.assertRaisesRegex(ValueError, "outside the Git tree"):
            self.check()

    def test_empty_or_incomplete_compiler_report_fails_the_gate(self):
        with self.assertRaisesRegex(ValueError, "No compiler dependency files"):
            self.check()
        for missing in self.sources:
            with self.subTest(missing=missing):
                self.dep("mind.d", [s for s in self.sources if s != missing])
                with self.assertRaisesRegex(ValueError, "incomplete"):
                    self.check()

    def test_workspace_build_script_is_refused(self):
        self.dep("mind.d", self.sources)
        self.dep("build_script_build.d", ["crates/state-core/build.rs"], "release/build/state-1")
        with self.assertRaisesRegex(ValueError, "unprovable"):
            self.check()


class ShallowMergeTests(unittest.TestCase):
    def test_real_depth_one_checkout_retains_parent_object_headers(self):
        """Real shallow clone reproduces the failed rev-list behavior; no mocks."""
        with tempfile.TemporaryDirectory() as tmp:
            root, clone = Path(tmp)/"origin", Path(tmp)/"clone"
            root.mkdir()
            git(root, "init", "-q")
            git(root, "config", "user.name", "CI Fixture")
            git(root, "config", "user.email", "ci-fixture@example.invalid")
            git(root, "commit", "--allow-empty", "-q", "-m", "base")
            base = git(root, "rev-parse", "HEAD").decode().strip()
            git(root, "checkout", "-q", "-b", "source")
            git(root, "commit", "--allow-empty", "-q", "-m", "branch")
            source = git(root, "rev-parse", "HEAD").decode().strip()
            git(root, "checkout", "-q", "-b", "synthetic", base)
            git(root, "merge", "-q", "--no-ff", "-m", "PR checkout merge", "source")
            subprocess.check_call(["git", "clone", "-q", "--depth=1", "--branch",
                                   "synthetic", root.resolve().as_uri(), str(clone)])
            self.assertEqual(len(git(clone, "rev-list", "--parents", "-n", "1",
                                     "HEAD").split()), 1)
            gate.check_merge_source(repo_root=str(clone), expected_source=source)
            with self.assertRaises(ValueError):
                gate.check_merge_source(repo_root=str(clone), expected_source=base)
            with self.assertRaises(ValueError):
                gate.check_merge_source(repo_root=str(clone), expected_source="0"*40)
            with self.assertRaises(ValueError):
                gate.check_merge_source(repo_root=str(clone), expected_source=source,
                                        expected_base="f"*40)
            gate.check_merge_source(repo_root=str(clone), expected_source=source,
                                    expected_base=base)


class DecisionTests(unittest.TestCase):
    def test_unrelated_push_reuses_verified_acceptance(self):
        self.assertEqual(gate.decision("pull_request", "auto", {"run_id": 1})[0], False)

    def test_missing_or_failed_receipt_triggers_full(self):
        self.assertEqual(gate.decision("pull_request", "auto", None)[0], True)

    def test_explicit_manual_final_release(self):
        for event, mode in (("pull_request", "final"), ("pull_request", "manual"),
                            ("workflow_dispatch", "manual"), ("push", "auto"),
                            ("pull_request", "invalid")):
            self.assertTrue(gate.decision(event, mode, {"run_id": 1})[0])

    def test_raw_receipt_rejects_invalid_and_reduced_tier(self):
        good = raw_receipt()
        gate.require_raw_receipt(good)
        for k, bad in (("target_files", 100), ("extracted_chunks", 999999),
                       ("approved_roots", 1), ("raw_bytes_unchanged", False),
                       ("sqlite_and_fts_integrity", "not-proven"),
                       ("fixture_sha256", "bad"), ("platform", "linux")):
            with self.subTest(k=k):
                changed = dict(good, **{k: bad})
                with self.assertRaises(ValueError):
                    gate.require_raw_receipt(changed)

    def test_attestation_does_not_accept_forged_raw_receipt(self):
        raw = json.dumps(raw_receipt()).encode()
        p = gate.make_proof(receipt=raw, source="a"*40, run_id=2, attempt=1,
                            pr=128, repo="owner/repo", event="pull_request", effective="d"*64,
                            head_ref="qualification")
        self.assertTrue(p["qualified"])
        with self.assertRaises(ValueError):
            gate.make_proof(receipt=b"{}", source="a"*40, run_id=2, attempt=1,
                            pr=128, repo="owner/repo", event="pull_request", effective="d"*64)

    def test_candidate_sqlcipher_requirements_are_explicit_not_file_inferred(self):
        self.assertTrue(gate.native_contract.requires_sqlcipher("KaisAbiyyi/mind-place", 127))
        self.assertFalse(gate.native_contract.requires_sqlcipher("KaisAbiyyi/mind-place", 129))
        self.assertFalse(gate.native_contract.requires_sqlcipher("KaisAbiyyi/mind-place", 9001))


class GovernanceIntegratedCandidateTests(unittest.TestCase):
    def test_integrated_governance_candidate_cannot_omit_vault_or_separated_product(self):
        self.assertTrue(gate.native_contract.requires_sqlcipher("KaisAbiyyi/mind-place", 141))
        self.assertTrue(gate.native_contract.requires_separated_product("KaisAbiyyi/mind-place", 141))


class AcceptancePrerequisiteTests(unittest.TestCase):
    def test_cached_100k_proof_reuse_requires_current_native_coordination_success(self):
        cached = {"run_id": 77, "artifact_id": 12}
        accepted, fresh = gate.select_acceptance_evidence(
            native_result="success", fresh=None, previous=cached,
            event="pull_request", mode="auto")
        self.assertIs(accepted, cached)
        self.assertFalse(fresh)
        for result in ("skipped", "failure", "cancelled", "neutral", "", None):
            with self.subTest(native_result=result), self.assertRaises(ValueError):
                gate.select_acceptance_evidence(
                    native_result=result, fresh=None, previous=cached,
                    event="pull_request", mode="auto")

    def test_fresh_100k_proof_also_requires_current_native_coordination_success(self):
        fresh = {"run_id": 88, "artifact_id": 22}
        accepted, is_fresh = gate.select_acceptance_evidence(
            native_result="success", fresh=fresh, previous=None,
            event="pull_request", mode="final")
        self.assertIs(accepted, fresh)
        self.assertTrue(is_fresh)
        with self.assertRaises(ValueError):
            gate.select_acceptance_evidence(
                native_result="skipped", fresh=fresh, previous=None,
                event="pull_request", mode="final")

    def test_workflow_keeps_cached_reuse_separate_from_native_coordination(self):
        root = Path(__file__).resolve().parents[2]
        source = (root / ".github/workflows/mp-10c-scale.yml").read_text()
        coordinator = source.split("  prerequisite-coordination:\n", 1)[1].split(
            "\n  document-scale:\n", 1)[0]
        coordinator_if = next(
            line.strip() for line in coordinator.splitlines()
            if line.strip().startswith("if:"))
        self.assertNotIn("run-heavy", coordinator_if)
        self.assertIn("workflow_dispatch", coordinator_if)
        self.assertIn("draft == false", coordinator_if)

        accepted = source.split("  qualification-accepted:\n", 1)[1]
        self.assertIn("prerequisite-coordination", accepted.splitlines()[1])
        self.assertIn("NATIVE_PREREQUISITE_RESULT: ${{ needs.prerequisite-coordination.result }}", accepted)
        self.assertIn('test "$PREREQUISITE_RESULT" = success', accepted)

        draft = source.split("  draft-qualification-pending:\n", 1)[1].split(
            "\n  qualification-accepted:\n", 1)[0]
        draft_if = next(line.strip() for line in draft.splitlines() if line.strip().startswith("if:"))
        self.assertIn("draft == true", draft_if)
        self.assertNotIn("run-heavy", draft_if)

    def workflow_jobs(self):
        root = Path(__file__).resolve().parents[2]
        source = (root / ".github/workflows/mp-10c-scale.yml").read_bytes()
        return gate.native_contract.parse_workflow_yaml(source)["jobs"]

    def test_scale_starts_after_smoke_without_waiting_for_native(self):
        scale = self.workflow_jobs()["document-scale"]
        self.assertEqual(scale["needs"], ["effective-input-gate", "document-smoke"])
        self.assertIn("run-heavy == 'true'", scale["if"])
        self.assertIn("draft == false", scale["if"])
        self.assertNotIn("prerequisite", scale["if"])
        self.assertNotIn("always()", scale["if"])

    def test_provenance_and_acceptance_need_native_success(self):
        jobs = self.workflow_jobs()
        provenance = jobs["provenance"]
        self.assertIn("prerequisite-coordination", provenance["needs"])
        self.assertIn("needs.prerequisite-coordination.result == 'success'", provenance["if"])
        self.assertIn("tier-passed == 'true'", provenance["if"])
        self.assertNotIn("always()", provenance["if"])
        for name in ("provenance", "qualification-accepted"):
            with self.subTest(job=name):
                env = jobs[name]["env"]
                self.assertEqual(env["NATIVE_PREREQUISITE_RESULT"],
                                 "${{ needs.prerequisite-coordination.result }}")
                for key in ("PR_NUMBER", "PR_HEAD_SHA", "PR_BASE_SHA", "PR_NATIVE_CHECKOUT_SHA",
                            "NATIVE_CONTRACT_FINGERPRINT", "NATIVE_CONTRACT_POLICY"):
                    self.assertIn(key, env)

    def test_native_only_rerun_uses_the_raw_receipt_of_the_scale_attempt(self):
        jobs = self.workflow_jobs()
        download = next(s for s in jobs["provenance"]["steps"]
                        if s.get("name") == "Download validated raw 100K receipt")
        self.assertEqual(
            download["with"]["name"],
            "mp10c-raw-100000-attempt-${{ needs.document-scale.outputs.scale-attempt }}")
        self.assertNotIn("prerequisite-coordination", jobs["document-scale"]["needs"])

    def test_dependabot_is_pending_and_never_accepted(self):
        jobs = self.workflow_jobs()
        ready = "github.event.pull_request.user.login != 'dependabot[bot]'"
        for name in ("document-scale", "prerequisite-coordination"):
            self.assertIn(ready, jobs[name]["if"])
        self.assertIn("user.login == 'dependabot[bot]'", jobs["draft-qualification-pending"]["if"])
        # A skipped required check counts as success on GitHub, so acceptance
        # must run for a Ready Dependabot PR and fail in its first step.
        accepted = jobs["qualification-accepted"]
        self.assertNotIn("dependabot", accepted["if"])
        first = accepted["steps"][0]
        self.assertIn("user.login == 'dependabot[bot]'", first["if"])
        self.assertIn("exit 1", first["run"])
        self.assertNotIn("dependabot", str(jobs["document-smoke"].get("if", "")))

    def test_encrypted_run_is_report_only(self):
        jobs = self.workflow_jobs()
        report = jobs["encrypted-scale-report"]
        self.assertIs(report["continue-on-error"], True)
        self.assertIn("REPORT ONLY", report["name"])
        self.assertEqual(report["env"]["MP_10C_ENCRYPTED_FILES"], "10000")
        for name, job in jobs.items():
            self.assertNotIn("encrypted-scale-report", job.get("needs", []), name)

    def test_smoke_proves_the_input_list_after_compiling(self):
        steps = [s.get("name") for s in self.workflow_jobs()["document-smoke"]["steps"]]
        self.assertLess(steps.index("Qualify real authorized document scale"),
                        steps.index("Prove the workload input list against the compiler"))

    def test_manual_operator_sequence_requires_ci_dispatch_before_mp10c(self):
        root = Path(__file__).resolve().parents[2]
        ci = (root / ".github/workflows/ci.yml").read_text()
        dispatch = ci.split("  workflow_dispatch:\n", 1)[1].split("\npermissions:", 1)[0]
        for field in ("pr_number", "head_sha", "base_sha"):
            with self.subTest(field=field):
                self.assertIn(field + ":", dispatch)
                self.assertIn("required: true", dispatch)
        self.assertIn("refs/pull/{0}/merge", ci)
        self.assertIn("github.event_name == 'workflow_dispatch'", ci)

        docs = (root / "docs/implementation-plan/mp-ci-100k-01-qualification-gate.md").read_text()
        sequence = docs.split("### Mandatory operator sequence: native CI first, MP-10C second", 1)[1]
        ci_dispatch = sequence.index(".github/workflows/ci.yml")
        scale_dispatch = sequence.index(".github/workflows/mp-10c-scale.yml")
        self.assertLess(ci_dispatch, scale_dispatch)
        self.assertIn("does not automatically dispatch CI", sequence)
        self.assertIn("native contract fingerprint", sequence)
        self.assertIn("explicitly PR-bound workflow_dispatch", docs)
        self.assertNotIn("workflow_dispatch runs are never accepted", docs)
        self.assertIn("manual", sequence)
        self.assertIn("final", sequence)


class DispatchTargetTests(unittest.TestCase):
    def setUp(self):
        self.pull = {"number": 127, "state": "open",
                     "head": {"sha": "a"*40, "ref": "feature/target", "repo": {"full_name": "owner/repo", "id": 1}},
                     "base": {"sha": "b"*40, "ref": "main", "repo": {"full_name": "owner/repo", "id": 1}}}

    def resolve(self, number="127", sha="a"*40, ref="refs/heads/feature/target"):
        with patch.object(gate, "api_json", return_value=self.pull):
            return gate.resolve_target(
                event="workflow_dispatch",
                payload={"inputs": {"pr_number": number, "head_sha": "a"*40, "base_sha": "b"*40}},
                repo="owner/repo", sha=sha, ref=ref, token="synthetic")

    def test_open_pr_exact_head_branch_is_required(self):
        self.assertEqual(self.resolve(), {
            "pr": 127, "head": "a"*40, "branch": "feature/target",
            "head_repo": "owner/repo", "head_repo_id": 1,
            "base_repo": "owner/repo", "base_repo_id": 1,
            "base_branch": "main", "base_sha": "b"*40,
        })
        for number in ("", "0", "-1", "127\n", 127):
            with self.subTest(number=number), self.assertRaises(ValueError):
                self.resolve(number=number)
        for sha, ref in (("b"*40, "refs/heads/feature/target"), ("a"*40, "refs/heads/main")):
            with self.subTest(sha=sha, ref=ref), self.assertRaises(ValueError):
                self.resolve(sha=sha, ref=ref)
        with patch.object(gate, "api_json", return_value=self.pull):
            with self.assertRaises(ValueError):
                gate.resolve_target(
                    event="workflow_dispatch",
                    payload={"inputs": {"pr_number": "127", "head_sha": "a"*40, "base_sha": "c"*40}},
                    repo="owner/repo", sha="a"*40, ref="refs/heads/feature/target", token="synthetic")

    def test_foreign_or_closed_pr_is_never_adopted(self):
        self.pull["head"]["repo"]["full_name"] = "foreign/repo"
        with self.assertRaises(ValueError):
            self.resolve()
        self.pull["head"]["repo"]["full_name"] = "owner/repo"
        self.pull["state"] = "closed"
        with self.assertRaises(ValueError):
            self.resolve()


class AttestationCliTests(unittest.TestCase):
    def test_real_cli_rejects_branch_only_dispatch_attestation(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            git(root, "init", "-q")
            git(root, "config", "user.name", "Synthetic CI fixture")
            git(root, "config", "user.email", "synthetic@example.invalid")
            (root / "Cargo.lock").write_text("synthetic dependencies")
            git(root, "add", ".")
            git(root, "commit", "-qm", "synthetic source")
            source = git(root, "rev-parse", "HEAD").decode().strip()
            fp = gate.fingerprint(str(root))
            receipt, event, output = root/"raw.json", root/"event.json", root/"proof.json"
            receipt.write_text(json.dumps(raw_receipt()))
            event.write_text(json.dumps({"inputs": {"pr_number": "127"}}))
            env = dict(os.environ, GITHUB_EVENT_NAME="workflow_dispatch",
                       GITHUB_REPOSITORY="owner/repo", GITHUB_SHA=source,
                       GITHUB_REF="refs/heads/qualification", GITHUB_EVENT_PATH=str(event),
                       GITHUB_RUN_ID="77", GITHUB_RUN_ATTEMPT="2",
                       SCALE_RUN_ATTEMPT="1", PR_NUMBER="127",
                       PR_HEAD_SHA=source, PR_HEAD_REF="qualification",
                       NATIVE_PREREQUISITE_RESULT="success", GH_TOKEN="synthetic",
                       EXPECTED_FINGERPRINT=fp)
            command = [sys.executable, str(Path(gate.__file__).resolve()), "attest",
                       "--receipt", str(receipt), "--output", str(output)]
            rejected = subprocess.run(command, cwd=root, env=env, capture_output=True, text=True)
            self.assertNotEqual(rejected.returncode, 0)
            self.assertIn("PR_HEAD_REPOSITORY", rejected.stderr)
            self.assertFalse(output.exists())


class CandidateIdentityTests(unittest.TestCase):
    def verify(self, *, live_error=None, **changes):
        env = dict(GITHUB_REPOSITORY="owner/repo", PR_NUMBER="127", PR_HEAD_SHA="a"*40,
                   PR_HEAD_REF="feature", PR_HEAD_REPOSITORY="owner/repo", PR_HEAD_REPOSITORY_ID="1",
                   PR_BASE_REPOSITORY="owner/repo", PR_BASE_REPOSITORY_ID="1", PR_BASE_REF="main",
                   PR_BASE_SHA="b"*40, PR_NATIVE_CHECKOUT_SHA="e"*40,
                   NATIVE_CONTRACT_FINGERPRINT="c"*64,
                   NATIVE_CONTRACT_POLICY=gate.native_contract.POLICY)
        event = changes.pop("event", "pull_request")
        env.update(changes)
        with patch.dict(os.environ, env), \
                patch.object(gate, "check_merge_source") as merge, \
                patch.object(gate.native_contract, "native_contract_fingerprint", return_value="c"*64), \
                patch.object(gate, "require_live_candidate", side_effect=live_error), \
                patch.object(gate, "verify_native_results", side_effect=AssertionError("identity only")):
            result = gate.verify_candidate_identity(
                event=event, repo="owner/repo", checkout="e"*40, token="synthetic")
            merge.assert_called_once_with(expected_source="a"*40, expected_base="b"*40)
            return result

    def test_exact_live_candidate_passes_without_native_results(self):
        candidate, contract = self.verify()
        self.assertEqual((candidate["pr"], candidate["head"], contract), (127, "a"*40, "c"*64))

    def test_any_identity_difference_is_refused_before_the_100k(self):
        for change in (dict(PR_NATIVE_CHECKOUT_SHA="f"*40), dict(NATIVE_CONTRACT_FINGERPRINT="d"*64),
                       dict(NATIVE_CONTRACT_POLICY="other"), dict(PR_HEAD_REPOSITORY="foreign/repo"),
                       dict(PR_HEAD_REPOSITORY_ID=""), dict(event="push"),
                       dict(live_error=ValueError("superseded"))):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.verify(**change)


class NativeResultGateTests(unittest.TestCase):
    """Drives main() with a passed 100K and every kind of native outcome."""
    def run_gate(self, command, *, native_result="success", native_error=None, output=None):
        calls = []
        candidate = {"pr": 127, "head": "a"*40}

        def identity(**_kwargs):
            calls.append("identity")
            return candidate, "c"*64

        def native(_repo, bound, contract, _token):
            calls.append("native")
            self.assertIs(bound, candidate)
            self.assertEqual(contract, "c"*64)
            if native_error:
                raise ValueError(native_error)

        env = dict(GITHUB_EVENT_NAME="pull_request", GITHUB_REPOSITORY="owner/repo",
                   GH_TOKEN="synthetic", EXPECTED_FINGERPRINT="d"*64, PR_NUMBER="127",
                   GITHUB_RUN_ID="77", GITHUB_RUN_ATTEMPT="2", SCALE_RUN_ATTEMPT="1",
                   PR_HEAD_SHA="a"*40, PR_HEAD_REF="qualification", GITHUB_STEP_SUMMARY="")
        if native_result is not None:
            env["NATIVE_PREREQUISITE_RESULT"] = native_result
        fresh = {"run_id": 77, "run_url": "https://example.invalid/77"}
        argv = ["gate", command]
        if output:
            receipt = output.parent / "raw.json"
            receipt.write_text(json.dumps(raw_receipt()))
            argv += ["--receipt", str(receipt), "--output", str(output)]
        with patch.dict(os.environ, env), patch.object(sys, "argv", argv), \
                patch.object(gate, "fingerprint", return_value="d"*64), \
                patch.object(gate, "verify_candidate_identity", side_effect=identity), \
                patch.object(gate, "verify_native_results", side_effect=native), \
                patch.object(gate, "require_live_candidate"), \
                patch.object(gate, "api_json", return_value={}), \
                patch.object(gate.subprocess, "check_output", return_value="b"*40 + "\n"), \
                patch.object(gate, "validated_candidate", return_value=fresh), patch("builtins.print"):
            if native_result is None:
                os.environ.pop("NATIVE_PREREQUISITE_RESULT", None)
            gate.main()
        return calls

    def test_preflight_checks_identity_but_not_native_results(self):
        self.assertEqual(self.run_gate("preflight", native_result=None), ["identity"])

    def test_acceptance_rechecks_native_results_itself(self):
        self.assertEqual(self.run_gate("accept"), ["identity", "native"])

    def test_passed_100k_is_never_accepted_without_native_success(self):
        for result in ("failure", "skipped", "cancelled", "", None):
            with self.subTest(result=result), self.assertRaisesRegex(ValueError, "not successful"):
                self.run_gate("accept", native_result=result)
        with self.assertRaisesRegex(ValueError, "lacks exact"):
            self.run_gate("accept", native_error="Frozen candidate lacks exact native jobs")

    def test_provenance_is_never_minted_without_native_success(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "proof.json"
            for result in ("failure", "skipped", "cancelled", "", None):
                with self.subTest(result=result), self.assertRaisesRegex(ValueError, "not successful"):
                    self.run_gate("attest", native_result=result, output=output)
            with self.assertRaisesRegex(ValueError, "lacks exact"):
                self.run_gate("attest", native_error="lacks exact native jobs", output=output)
            self.assertFalse(output.exists())

    def test_native_only_rerun_mints_provenance_from_the_first_scale_attempt(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "proof.json"
            self.assertEqual(self.run_gate("attest", output=output), ["identity", "native"])
            proof = json.loads(output.read_text())
            self.assertEqual((proof["scale_run_attempt"], proof["run_attempt"]), (1, 2))
            self.assertEqual(proof["fingerprint_policy"], "mp10c-workload/v3")


class PriorProofTests(unittest.TestCase):
    def setUp(self):
        self.repo, self.pr = "owner/repo", 128
        self.tree = [{"type": "blob", "mode": "100644", "sha": "e"*40, "path": "Cargo.lock"}]
        self.scale_bytes = b"jobs:\n  document-smoke:\n    runs-on: windows-latest\n    steps:\n      - run: cargo test smoke\n  document-scale:\n    name: Windows approved documents / 100000 files\n    runs-on: windows-latest\n    steps:\n      - run: cargo test full\n  provenance:\n    name: Source-bound 100K provenance (no indexing)\n    runs-on: ubuntu-latest\n"
        self.scale_sha = hashlib.sha1(b"blob " + str(len(self.scale_bytes)).encode() + b"\0" + self.scale_bytes).hexdigest()
        self.tree.append({"type": "blob", "mode": "100644", "sha": self.scale_sha,
                          "path": ".github/workflows/mp-10c-scale.yml"})
        self.fp = gate.fingerprint_entries([(x["mode"].encode(), x["sha"].encode(), x["path"].encode()) for x in self.tree], scale_workflow=self.scale_bytes)
        self.raw = json.dumps(raw_receipt(), sort_keys=True).encode()
        self.run = {
            "id": 77, "run_attempt": 1, "head_sha": "a"*40, "event": "pull_request",
            "head_branch": "qualification",
            "path": ".github/workflows/mp-10c-scale.yml",
            "status": "completed", "conclusion": "success",
            "pull_requests": [{"number": 128}], "html_url": "https://github.com/owner/repo/actions/runs/77",
        }
        self.proof = gate.make_proof(
            receipt=self.raw, source="b"*40, head_sha="a"*40, run_id=77, attempt=1, pr=self.pr,
            repo=self.repo, event="pull_request", effective=self.fp, head_ref="qualification")
        stream = io.BytesIO()
        with zipfile.ZipFile(stream, "w") as z:
            z.writestr("mp10c-provenance.json", json.dumps(self.proof))
            z.writestr("mp10c-100000.json", self.raw)
        self.archive = stream.getvalue()
        self.artifact = {
            "id": 12, "name": gate.artifact_name(gate.ARTIFACT, 1), "expired": False,
            "archive_download_url": "https://api.github.com/artifact.zip",
            "digest": "sha256:" + hashlib.sha256(self.archive).hexdigest(),
            "workflow_run": {"id": 77}
        }
        raw_stream = io.BytesIO()
        with zipfile.ZipFile(raw_stream, "w") as z:
            z.writestr("mp10c-100000.json", self.raw)
        self.raw_archive = raw_stream.getvalue()
        self.raw_artifact = {
            "id": 13, "name": gate.artifact_name(gate.RAW_ARTIFACT, 1), "expired": False,
            "archive_download_url": "https://api.github.com/raw.zip",
            "digest": "sha256:" + hashlib.sha256(self.raw_archive).hexdigest(),
            "workflow_run": {"id": 77}
        }
        self.jobs = {"jobs": [
            {"name": gate.FULL_JOB, "conclusion": "success",
             "steps": [{"name": n, "conclusion": "success"} for n in (
                 "Qualify real authorized document scale", "Validate exact-tier receipt",
                 "Upload validated raw 100K receipt")]},
            {"name": gate.PROOF_JOB, "conclusion": "success",
             "steps": [{"name": n, "conclusion": "success"} for n in (
                 "Mint source-bound 100K provenance",
                 "Upload qualified receipt and provenance")]}
        ]}
        self.jobs["total_count"] = len(self.jobs["jobs"])
        for index, job in enumerate(self.jobs["jobs"]):
            job.update(id=100 + index, run_id=77, run_attempt=1,
                       status="completed",
                       labels=["windows-latest"] if index == 0 else ["ubuntu-latest"])
            for step in job["steps"]:
                step["status"] = "completed"
        self.artifact_total = 2
        self.jobs_by_attempt = {}

    def repack(self):
        stream = io.BytesIO()
        with zipfile.ZipFile(stream, "w") as z:
            z.writestr("mp10c-provenance.json", json.dumps(self.proof))
            z.writestr("mp10c-100000.json", self.raw)
        self.archive = stream.getvalue()
        self.artifact["digest"] = "sha256:" + hashlib.sha256(self.archive).hexdigest()

    def check(self):
        def fake_api(url, _token):
            if "/jobs?" in url:
                attempt = int(url.split("/attempts/", 1)[1].split("/", 1)[0])
                return self.jobs_by_attempt.get(attempt, self.jobs)
            if "/artifacts?" in url:
                return {"total_count": self.artifact_total,
                        "artifacts": [self.artifact, self.raw_artifact]}
            if "/runs?" in url:
                return {"workflow_runs": [self.run]}
            if "/git/commits/" in url:
                return {"sha": self.proof["checkout_sha"], "parents": [{"sha": "c"*40}, {"sha": "a"*40}],
                        "tree": {"sha": "f"*40}}
            if "/git/trees/" in url:
                return {"sha": "f"*40, "truncated": False, "tree": self.tree}
            if "/git/blobs/" in url:
                return {"sha": self.scale_sha, "encoding": "base64", "size": len(self.scale_bytes),
                        "content": __import__("base64").b64encode(self.scale_bytes).decode()}
            if "/pulls/128" in url:
                return {"number": self.pr, "head": {"sha": "a"*40, "ref": "qualification",
                                                       "repo": {"full_name": self.repo}},
                        "base": {"repo": {"full_name": self.repo}}}
            raise AssertionError(url)
        def fake_artifact(url, _token):
            if url == self.artifact["archive_download_url"]:
                return self.archive
            if url == self.raw_artifact["archive_download_url"]:
                return self.raw_archive
            raise AssertionError(url)
        with patch.object(gate, "api_json", side_effect=fake_api), patch.object(
            gate, "artifact_bytes", side_effect=fake_artifact):
            return gate.find_accepted(token="dummy", repo=self.repo, pr=self.pr, desired=self.fp)

    def test_valid_previous_receipt_and_successful_full_job(self):
        result = self.check()
        self.assertEqual(result["run_id"], 77)
        self.assertEqual(result["artifact_id"], 12)



    def test_incomplete_proof_job_and_artifact_listings_deny_reuse(self):
        self.assertIsNotNone(self.check())
        self.jobs["total_count"] += 1
        self.assertIsNone(self.check())
        self.jobs["total_count"] -= 1
        self.artifact_total += 1
        self.assertIsNone(self.check())

    def test_duplicate_proof_jobs_deny_reuse_even_when_only_one_succeeds(self):
        original = copy.deepcopy(self.jobs)
        for index in (0, 1):
            for conclusion in ("success", "skipped", "failure"):
                with self.subTest(index=index, conclusion=conclusion):
                    self.jobs = copy.deepcopy(original)
                    duplicate = copy.deepcopy(self.jobs["jobs"][index])
                    duplicate["id"] = 999
                    duplicate["conclusion"] = conclusion
                    self.jobs["jobs"].append(duplicate)
                    self.jobs["total_count"] += 1
                    self.assertIsNone(self.check())

    def test_duplicate_proof_steps_deny_reuse_even_when_one_is_skipped(self):
        original = copy.deepcopy(self.jobs)
        for index in (0, 1):
            for conclusion in ("success", "skipped", "failure"):
                with self.subTest(index=index, conclusion=conclusion):
                    self.jobs = copy.deepcopy(original)
                    duplicate = dict(self.jobs["jobs"][index]["steps"][0],
                                     conclusion=conclusion)
                    self.jobs["jobs"][index]["steps"].append(duplicate)
                    self.assertIsNone(self.check())

    def test_unfinished_proof_jobs_and_steps_deny_reuse(self):
        original = copy.deepcopy(self.jobs)
        for index in (0, 1):
            with self.subTest(index=index, field="job status"):
                self.jobs = copy.deepcopy(original)
                self.jobs["jobs"][index]["status"] = "in_progress"
                self.assertIsNone(self.check())
            with self.subTest(index=index, field="step status"):
                self.jobs = copy.deepcopy(original)
                self.jobs["jobs"][index]["steps"][0]["status"] = "in_progress"
                self.assertIsNone(self.check())

    def test_foreign_run_or_attempt_in_proof_jobs_denies_reuse(self):
        original = copy.deepcopy(self.jobs)
        for index in (0, 1):
            for key, value in (("run_id", 88), ("run_attempt", 2)):
                with self.subTest(index=index, key=key):
                    self.jobs = copy.deepcopy(original)
                    self.jobs["jobs"][index][key] = value
                    self.assertIsNone(self.check())

    def test_non_windows_scale_runner_denies_proof_reuse(self):
        for labels in (["ubuntu-latest"], [], None):
            with self.subTest(labels=labels):
                self.jobs["jobs"][0]["labels"] = labels
                self.assertIsNone(self.check())

    def test_proofs_of_older_policies_are_never_reused(self):
        self.assertIsNotNone(self.check())
        for policy in (None, "legacy/v1", "mp10c-workload/v1", "mp10c-workload/v2"):
            with self.subTest(policy=policy):
                self.proof.pop("fingerprint_policy", None)
                if policy:
                    self.proof["fingerprint_policy"] = policy
                self.repack()
                self.assertIsNone(self.check())

    def test_changed_scale_semantics_refuse_proof_reuse(self):
        self.scale_bytes = self.scale_bytes.replace(b"cargo test full", b"cargo test changed")
        self.scale_sha = hashlib.sha1(b"blob " + str(len(self.scale_bytes)).encode() + b"\0" + self.scale_bytes).hexdigest()
        self.tree[-1]["sha"] = self.scale_sha
        self.assertIsNone(self.check())

    def test_invalid_raw_receipt_is_refused_even_with_matching_hash(self):
        self.raw = b'{"schema": "invalid"}'
        self.proof["raw_receipt_sha256"] = hashlib.sha256(self.raw).hexdigest()
        self.repack()
        self.assertIsNone(self.check())

    def test_mixed_pr_history_fingerprint_not_latest_commit(self):
        self.assertIsNotNone(self.check())  # same inputs, independent of unrelated SHA
        changed = self.fp
        self.fp = "f" * 64
        self.assertIsNone(self.check())  # changed effective input since qualification
        self.fp = changed

    def test_reject_missing_corrupted_or_foreign_raw_artifact(self):
        self.raw_artifact["expired"] = True
        self.assertIsNone(self.check())
        self.raw_artifact["expired"] = False
        self.raw_artifact["digest"] = "sha256:" + "0"*64
        self.assertIsNone(self.check())
        self.raw_artifact["digest"] = "sha256:" + hashlib.sha256(self.raw_archive).hexdigest()
        self.raw_artifact["workflow_run"]["id"] = 999
        self.assertIsNone(self.check())

    def test_attestation_must_succeed_separately_from_indexing(self):
        self.jobs["jobs"][1]["conclusion"] = "failure"
        self.assertIsNone(self.check())
        self.jobs["jobs"][1]["conclusion"] = "success"
        self.jobs["jobs"][1]["steps"][0]["conclusion"] = "failure"
        self.assertIsNone(self.check())

    def test_reject_missing_expired_or_tampered_artifact(self):
        self.artifact["expired"] = True
        self.assertIsNone(self.check())
        self.artifact["expired"] = False
        self.artifact["digest"] = "sha256:" + "0" * 64
        self.assertIsNone(self.check())
        self.artifact["digest"] = "sha256:" + hashlib.sha256(self.archive).hexdigest()
        self.artifact["name"] = "mp10c-document-100"  # smoke is not full
        self.assertIsNone(self.check())

    def test_reject_failed_cancelled_skipped_100k_job(self):
        self.jobs["jobs"][0]["conclusion"] = "skipped"
        self.assertIsNone(self.check())
        self.jobs["jobs"][0]["conclusion"] = "success"
        self.jobs["jobs"][0]["steps"][0]["conclusion"] = "failure"
        self.assertIsNone(self.check())
        self.jobs["jobs"][0]["steps"][0]["conclusion"] = "success"
        self.run["conclusion"] = "cancelled"
        self.assertIsNone(self.check())

    def test_reject_other_pr_attempt_stale_source_or_invalid_raw(self):
        with self.assertRaises(ValueError):
            gate.validate_proof(self.proof, self.raw, run=dict(self.run, run_attempt=2),
                                artifact=self.artifact, pr=self.pr, repo=self.repo, desired=self.fp)
        with self.assertRaises(ValueError):
            gate.validate_proof(self.proof, self.raw, run=self.run, artifact=self.artifact,
                                pr=127, repo=self.repo, desired=self.fp)
        with self.assertRaises(ValueError):
            gate.validate_proof(self.proof, b"{}", run=self.run, artifact=self.artifact,
                                pr=self.pr, repo=self.repo, desired=self.fp)


    def test_pr_run_head_differs_from_synthetic_merge_checkout(self):
        # GitHub Actions pull_request runs record branch HEAD but checkout
        # executes the merge ref. Both must be preserved, not equated.
        self.proof["checkout_sha"] = "b" * 40
        self.proof["source_sha"] = "a" * 40
        gate.validate_proof(self.proof, self.raw, run=self.run, artifact=self.artifact,
                            pr=self.pr, repo=self.repo, desired=self.fp)
        self.proof["source_sha"] = "b" * 40
        with self.assertRaises(ValueError):
            gate.validate_proof(self.proof, self.raw, run=self.run, artifact=self.artifact,
                                pr=self.pr, repo=self.repo, desired=self.fp)

    def test_only_same_pr_can_reuse(self):
        self.run["pull_requests"] = [{"number": 127}]
        self.assertIsNone(self.check())

    def test_dispatch_proof_is_reusable_for_its_bound_pr(self):
        self.run["event"] = "workflow_dispatch"
        self.proof["event"] = "workflow_dispatch"
        self.proof["checkout_sha"] = self.proof["source_sha"]
        gate.validate_proof(self.proof, self.raw, run=self.run, artifact=self.artifact,
                            pr=self.pr, repo=self.repo, desired=self.fp)
        self.run["pull_requests"] = []
        self.repack()
        self.assertIsNotNone(self.check())

    def test_recompute_github_tree_rejects_a_forged_fingerprint(self):
        self.tree[0]["sha"] = "0"*40
        self.assertIsNone(self.check())

    def test_failed_attestation_retry_preserves_original_scale_attempt(self):
        self.run["run_attempt"] = 2
        self.proof["run_attempt"] = 2
        self.artifact["name"] = gate.artifact_name(gate.ARTIFACT, 2)
        retry = {"total_count": 1, "jobs": [copy.deepcopy(self.jobs["jobs"][1])]}
        retry["jobs"][0]["run_attempt"] = 2
        self.jobs["jobs"][1]["conclusion"] = "failure"
        self.jobs_by_attempt[2] = retry
        self.repack()
        self.assertIsNotNone(self.check())
        self.raw_artifact["name"] = gate.artifact_name(gate.RAW_ARTIFACT, 2)
        self.assertIsNone(self.check())

    def test_event_mismatch_and_unbound_dispatch_are_rejected(self):
        for event, pr in (("workflow_dispatch", self.pr), ("pull_request", 0)):
            with self.subTest(event=event, pr=pr):
                with self.assertRaises(ValueError):
                    gate.validate_proof(dict(self.proof, event=event, pr_number=pr), self.raw,
                                        run=self.run, artifact=self.artifact,
                                        pr=pr, repo=self.repo, desired=self.fp)

    def test_failed_api_lookup_must_not_grant_proof(self):
        with patch.object(gate, "api_json", side_effect=OSError("unavailable")):
            with self.assertRaises(OSError):
                gate.find_accepted(token="dummy", repo=self.repo, pr=self.pr, desired=self.fp)


if __name__ == "__main__":
    unittest.main()

"""Verify two-way catalog reads and writes between two schema-15 Lumen builds.

Supply trusted CLI binaries. All photos, CLI data and SQLite files are disposable.
This is a compatibility check, not an installer or a forward migration test.
"""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import struct
import subprocess
import tempfile
import zlib


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def photo(seed):
    """Four small, distinct RGB images without Pillow or checked-in assets."""
    def chunk(kind, data):
        crc = zlib.crc32(kind + data)
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc)

    header = struct.pack(">IIBBBBB", 40, 30, 8, 2, 0, 0, 0)
    pixels = b"".join(
        b"\0" + bytes((30 + 40 * seed, 6 * y, 192)) * 40 for y in range(30)
    )
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))


def images(folder):
    return {p.name: hashlib.sha256(p.read_bytes()).digest() for p in folder.glob("*.png")}


class Check:
    def __init__(self, root):
        self.root = root
        self.data = root / "catalog data"
        self.db = self.data / "catalog" / "catalog.sqlite3"
        self.folder = root / "本地照片"
        self.folder.mkdir()
        for i in range(4):
            (self.folder / f"试片 {i}.png").write_bytes(photo(i))
        self.hashes = images(self.folder)

    def call(self, *operations):
        payload = "".join(
            json.dumps({"id": i, "command": cmd, "params": args}, ensure_ascii=False) + "\n"
            for i, (cmd, args) in enumerate(operations, start=1)
        )
        proc = subprocess.run(
            [self.exe, "--data-dir", self.data, "stdio"],
            cwd=self.root, env=dict(os.environ, NEBULUME_DATA_DIR=str(self.data)),
            input=payload, capture_output=True, encoding="utf-8", timeout=90, check=True,
        )
        # Split on the transport's LF only. A filename may contain other Unicode separators.
        replies = [json.loads(line) for line in proc.stdout.split("\n") if line]
        require(len(replies) == len(operations), "Unexpected number of CLI responses")
        out = []
        for i, (reply, (cmd, _)) in enumerate(zip(replies, operations), start=1):
            require(reply.get("id") == i and not reply.get("error") and "result" in reply,
                    f"Command failed or out of sequence: {cmd}")
            out.append(reply["result"])
        return out

    def open(self, exe):
        self.exe = exe
        info, = self.call(("system.info", {}))
        require(info.get("originals_read_only"), "Expected read-only originals")
        require(self.db.is_file() and self.db.resolve() == self.db, "Unexpected catalog path")
        if info.get("data_dir"):
            require(self.data.samefile(info["data_dir"]), "Data directory mismatch")
        require(self.call(("storage.list", {})) == [[]], "Unexpected storage profile")
        self.integrity()
        return info["version"]

    def integrity(self):
        uri = self.db.as_uri() + "?mode=ro"
        with contextlib.closing(sqlite3.connect(uri, uri=True)) as db:
            require(db.execute("PRAGMA user_version").fetchone() == (15,), "Requires schema 15")
            require(db.execute("PRAGMA integrity_check").fetchall() == [("ok",)], "SQLite integrity")
            require(not db.execute("PRAGMA foreign_key_check").fetchall(), "Foreign keys")
        require(images(self.folder) == self.hashes, "Original photos changed")

    def seed(self):
        require(self.call(("library.list", {})) == [[]], "Expected an empty catalog")
        _, library = self.call(
            ("xmp.policy.set", {"auto_write": False}),
            ("library.add", {"name": "兼容性检查", "root": str(self.folder)}),
        )
        self.library = library["id"]
        params = {"library_id": self.library}
        scan, result = self.call(("library.scan", params), ("asset.list", params))
        self.ids = [record["id"] for record in result["items"]]
        require(scan["indexed"] == len(set(self.ids)) == 4, "Expected four distinct photos")
        first = self.ids[0]
        *_, album = self.call(
            ("asset.rate", {"id": first, "rating": 4}),
            ("asset.flag", {"id": first, "flag": "pick"}),
            ("asset.label", {"id": first, "color_label": "green"}),
            ("asset.keywords.set", {"ids": [first], "add": ["风景 > 湖畔"]}),
            ("asset.crop", {"id": first, "x": 0.1, "y": 0.2, "width": 0.7, "height": 0.6}),
            ("edit.set", {"id": first, "patch": {"tone": {"exposure": 0.5}}}),
            ("collection.create", {**params, "name": "用于回读", "kind": "manual"}),
        )
        self.album = album["id"]
        self.call(("collection.add_assets", {"id": self.album, "asset_ids": self.ids[:2]}))
        rows = self.snapshot()
        item = rows[0]
        require(item["flag"] == "pick" and item["color_label"] == "green"
                and item["rating"] == 4 and item["crop"] and item["keywords"]
                and item["edit"]["tone"]["exposure"] == 0.5, "Incomplete fixture")
        return rows

    def snapshot(self):
        params = {"library_id": self.library}
        libs, album, members, listing, policy, *rows = self.call(
            ("library.list", {}), ("collection.get", {"id": self.album}),
            ("asset.ids", {**params, "collection_id": self.album}),
            ("asset.list", params), ("xmp.policy.get", {}),
            *(("asset.get", {"id": key}) for key in self.ids),
        )
        require(len(libs) == 1 and libs[0]["id"] == self.library
                and self.folder.samefile(libs[0]["root"]), "Library changed")
        require(album["name"] == "用于回读" and album["item_count"] == 2
                and sorted(members["ids"]) == sorted(self.ids[:2]), "Collection changed")
        require(listing["total"] == 4 and [a["id"] for a in rows] == self.ids, "IDs changed")
        require(not policy["auto_write"], "Sidecar policy changed")
        self.integrity()
        keys = ("filename", "id", "rating", "color_label", "flag", "keywords", "crop", "edit")
        return [{k: row.get(k) for k in keys} for row in rows]

    def verify(self, previous, candidate):
        old = self.open(previous)
        first = self.seed()
        print(f"1/4 Previous build {old} created a catalog with four photos")
        new = self.open(candidate)
        require(self.snapshot() == first, "Candidate could not read previous data")
        self.call(
            ("asset.mark_batch", {"ids": self.ids[1:3], "rating": 3, "return_changes": True}),
            ("edit.set", {"id": self.ids[1], "patch": {"tone": {"contrast": 8}}}),
            ("asset.keywords.set", {"ids": [self.ids[2]], "add": ["风景 > 山林"]}),
        )
        second = self.snapshot()
        require(second[0] == first[0] and second[3] == first[3]
                and second[1]["rating"] == second[2]["rating"] == 3
                and second[1]["edit"]["tone"]["contrast"] == 8
                and second[2]["keywords"], "Candidate edits did not persist")
        print(f"2/4 Candidate {new} preserved existing data and wrote new edits")
        self.open(previous)
        require(self.snapshot() == second, "Previous build could not read candidate data")
        self.call(("asset.rate", {"id": self.ids[3], "rating": 1}))
        expected = [*second[:3], {**second[3], "rating": 1}]
        require(self.snapshot() == expected, "Previous build changed unrelated data")
        print("3/4 Previous build preserved edits and added a rating")
        self.open(candidate)
        require(self.snapshot() == expected, "Candidate could not read final state")
        print("4/4 Candidate read back all fields. SQLite, foreign keys and SHA-256 passed")

    def verify_workflows(self, previous, candidate):
        """Exercise an older writer that has no knowledge of the workflow table."""
        params = {"library_id": self.library, "stages": ["校对", "印刷"]}
        first, second = self.call(
            ("workflow.create", {**params, "name": "样书"}),
            ("workflow.create", {**params, "name": "展览"}),
        )
        require(first["id"] != second["id"], "Jobs on the same source were merged")
        saved, = self.call(("workflow.update", {
            "id": first["id"], "expected_revision": first["revision"], "completed": 1,
        }))
        require(saved["completed"] == 1 and second["completed"] == 0, "Stages were coupled")

        self.open(previous)
        self.call(("asset.mark_batch", {"ids": self.ids, "rating": 5, "flag": "pick"}))
        require(all(row["rating"] == 5 and row["flag"] == "pick" for row in self.snapshot()),
                "Previous build did not persist the new marks")
        self.open(candidate)
        for original in (saved, second):
            current, stats = self.call(
                ("workflow.get", {"id": original["id"]}),
                ("asset.stats", {"library_id": self.library, "workflow_id": original["id"]}),
            )
            require(current == original and stats["picks"] == 4,
                    "Shared marks or independent stages changed after a previous-version write")
        print("Previous writer updated shared marks. Stages stayed at 1/2 and 0/2")

        # The only permitted target is the generated four-photo library.
        self.open(previous)
        self.snapshot()
        self.call(("library.remove", {"id": self.library}))
        self.integrity()
        self.open(candidate)
        result, = self.call(("workflow.list", {}))
        jobs = {item["id"]: item for item in result["items"]}
        require(len(jobs) == 2, "Removing the temporary library lost a workflow")
        for original in (saved, second):
            job = jobs[original["id"]]
            require(job["source_unavailable"] and job["completed"] == original["completed"]
                    and job["revision"] == original["revision"] + 1,
                    "Previous writer failed to detach the source safely")
        self.integrity()
        print("Previous writer detached the temporary library. Both workflows survived")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--previous", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument(
        "--workflows", action="store_true",
        help="Require workflow commands on the candidate and test an older writer",
    )
    args = parser.parse_args()
    old = args.previous.resolve(strict=True)
    new = args.candidate.resolve(strict=True)
    if not old.is_file() or not new.is_file() or old.samefile(new):
        parser.error("Pass two distinct CLI binaries")
    with tempfile.TemporaryDirectory(prefix="lumen-compat-") as directory:
        check = Check(Path(directory).resolve())
        check.verify(old, new)
        if args.workflows:
            check.verify_workflows(old, new)


if __name__ == "__main__":
    main()

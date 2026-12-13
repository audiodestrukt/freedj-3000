#!/usr/bin/env python3
"""Checks for vs_pioneer.py and figures.json that need no build and no hardware.

    python3 tools/bench/test_vs_pioneer.py

What they guard: a lead is never claimed without a number on both sides;
every Pioneer figure names a published source (never firmware); the
probes' parsers read what the tools actually print; and the README's table
is the one figures.json produces, so it cannot go stale by hand-editing.
"""
import copy, json, os, sys, tempfile, unittest
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import vs_pioneer as vp

FIG = json.loads(vp.FIGURES.read_text())


def row(p, o, better="lower", **kw):
    return {"id": "x", "what": "x", "better": better,
            "pioneer": {"model": "P", "value": p, "text": str(p), "source": kw.pop("psrc", "manual p.1")},
            "opendeck": {"value": o, "text": str(o), "source": "here"}, **kw}


class Verdict(unittest.TestCase):
    def test_lower_is_better(self):
        self.assertEqual(vp.verdict(row(2.0, 1.0)), "OpenDeck ahead (2.0×)")
        self.assertEqual(vp.verdict(row(1.0, 2.0)), "Pioneer ahead (2.0×)")

    def test_higher_is_better(self):
        self.assertEqual(vp.verdict(row(96, 192, better="higher")), "OpenDeck ahead (2.0×)")
        self.assertEqual(vp.verdict(row(1.0, 0.0208)), "OpenDeck ahead (48×)")

    def test_within_ten_percent_is_level(self):
        self.assertEqual(vp.verdict(row(1.33, 1.23)), "level")
        self.assertEqual(vp.verdict(row(1.0, 1.1)), "level")
        self.assertNotEqual(vp.verdict(row(1.0, 1.2)), "level")

    def test_no_pioneer_number_no_lead(self):
        self.assertEqual(vp.verdict(row(None, 1.0, psrc="to measure: film it")), "to measure on Pioneer hardware")
        self.assertEqual(vp.verdict(row(None, 1.0, psrc="spec page")), "not published")
        self.assertEqual(vp.verdict(row(1.0, None)), "to measure on OpenDeck")

    def test_no_direction_no_lead(self):
        self.assertEqual(vp.verdict(row(1.0, 2.0, better=None)), "—")
        self.assertEqual(vp.verdict(row(1.0, 2.0, better=None, verdict="level")), "level")


class Figures(unittest.TestCase):
    def test_a_lead_has_numbers_on_both_sides(self):
        for r in FIG["rows"]:
            v = vp.verdict(r)
            if "ahead" in v:
                self.assertIsNotNone(r["pioneer"]["value"], r["id"])
                self.assertIsNotNone(r["opendeck"]["value"], r["id"])
                self.assertIn(r["better"], ("lower", "higher"), r["id"])

    def test_every_pioneer_figure_has_a_source_and_none_is_firmware(self):
        for r in FIG["rows"]:
            src = r["pioneer"]["source"]
            self.assertTrue(src.strip(), r["id"])
            self.assertNotIn("firmware", src.lower(), f"{r['id']}: clean room, published figures only")
            if r["pioneer"]["value"] is not None:
                self.assertFalse(src.startswith("to measure"), f"{r['id']}: a number with no source")

    def test_ids_are_unique_and_probes_known(self):
        ids = [r["id"] for r in FIG["rows"]]
        self.assertEqual(len(ids), len(set(ids)))
        for r in FIG["rows"]:
            if "probe" in r:
                self.assertIn(r["probe"], vp.PROBES, r["id"])

    def test_the_readme_table_is_the_generated_one(self):
        text = vp.README.read_text()
        a, b = text.index(vp.START) + len(vp.START), text.index(vp.END)
        self.assertEqual(text[a:b].strip(), vp.table(FIG["rows"], readme=True).strip(),
                         "README is out of date: run tools/bench/vs_pioneer.py --probes none --write")

    def test_the_doc_lists_what_to_measure(self):
        d = vp.doc(FIG, "2026-01-01")
        for r in vp.to_measure(FIG["rows"]):
            self.assertIn(r["what"], d)
        self.assertIn("| Link beat timing", d)


class Parsers(unittest.TestCase):
    def test_grid(self):
        g = vp.parse_grid("  120.00 BPM @ 44100 Hz ...\ngrid_precision: cases=10 worst_ppm=3.05 worst_drift_ms_per_6min=1.098\n")
        self.assertEqual(g, {"cases": 10, "worst_ppm": 3.05, "drift_ms_6min": 1.098})
        self.assertIsNone(vp.parse_grid("error: could not compile"))

    def test_downbeat(self):
        out = ("31 tracks: beat 1 as rekordbox's on 27 (87%); counting from the first beat would get 25\n"
               "rekordbox's beat 1 at first-beat index (rows) vs ours (columns): [[23, 0, 0, 2]]\n")
        self.assertEqual(vp.parse_downbeat(out), {"tracks": 31, "same": 27})

    def test_drift(self):
        # The result.json drift.py writes per configuration (a real one, trimmed).
        with tempfile.TemporaryDirectory() as work:
            for name, slope in (("skew", -0.0426), ("r36", 0.0207)):
                os.mkdir(os.path.join(work, name))
                with open(os.path.join(work, name, "result.json"), "w") as f:
                    json.dump({"link": {"n": 358, "slope_ms_min": 0.12},
                               "audio": {"n": 189, "mean_ms": 67.06, "slope_ms_min": slope}, "cal_ms": 6.7}, f)
            os.mkdir(os.path.join(work, "desktop"))           # never synced: no result
            with open(os.path.join(work, "desktop", "result.json"), "w") as f:
                json.dump({"link": None, "audio": None}, f)
            self.assertEqual(vp.parse_drift(work), {"r36": 0.0207, "skew": -0.0426})

    def test_load(self):
        log = ("[2026-12-13T17:57:05.731753Z INFO  opendeck_app::audio] decoding /x/track.mp3\n"
               "[2026-12-13T17:57:05.957486Z INFO  opendeck_app::audio] audio playback started (Rubber Band R3 key-lock pipeline)\n"
               "MESA: info: no stamp on this line\n"
               "[2026-12-13T17:57:06.304304Z INFO  opendeck_app] waveform done: 26988 columns, 135.0 BPM in 0.3s\n")
        l = vp.parse_load(log)
        self.assertAlmostEqual(l["playable_ms"], 225.733, places=2)
        self.assertAlmostEqual(l["ready_ms"], 572.551, places=2)
        self.assertIsNone(vp.parse_load(log.split("MESA")[0]))          # never got to the waveform

    def test_load_across_midnight(self):
        log = ("[2026-12-13T23:59:59.900000Z INFO  a] decoding f\n"
               "[2026-12-14T00:00:00.100000Z INFO  a] audio playback started\n"
               "[2026-12-14T00:00:00.400000Z INFO  a] waveform done\n")
        self.assertAlmostEqual(vp.parse_load(log)["ready_ms"], 500.0, places=3)


class Writing(unittest.TestCase):
    def test_splice_replaces_only_the_block(self):
        t = f"top\n{vp.START}\nold\n{vp.END}\nbottom\n"
        self.assertEqual(vp.splice(t, "new"), f"top\n{vp.START}\nnew\n{vp.END}\nbottom\n")
        with self.assertRaises(ValueError):
            vp.splice("no markers", "new")

    def test_apply_stores_the_probes(self):
        f = vp.apply(copy.deepcopy(FIG), {
            "grid": {"cases": 10, "worst_ppm": 2.5, "drift_ms_6min": 0.9},
            "load": {"runs": 5, "playable_ms": 240.0, "ready_ms": 600.0},
            "drift": {"desktop": -0.3, "skew": 0.1},
            "downbeat": {"tracks": 31, "same": 28},
        }, "2027-01-01")
        rows = {r["id"]: r["opendeck"] for r in f["rows"]}
        self.assertEqual((rows["tempo_ppm"]["value"], rows["tempo_ppm"]["date"]), (2.5, "2027-01-01"))
        self.assertEqual(rows["load"]["value"], 0.6)
        self.assertIn("0.24 s", rows["load"]["text"])
        self.assertEqual(rows["sync_drift"]["value"], 0.3)
        agree = {a.get("id"): a for a in f["agreement"]}
        self.assertTrue(agree["downbeat"]["text"].startswith("28 of 31"))


if __name__ == "__main__":
    unittest.main()

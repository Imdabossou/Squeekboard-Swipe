#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Turn FUTO's recorded swipes into what swipe-bench reads.

usage: convert.py RECORDINGS.jsonl > SWIPES.tsv

The recordings: https://huggingface.co/datasets/futo-org/swipe.futo.org (MIT)
"""
import json, re, sys

for line in open(sys.argv[1], encoding="utf-8"):
    try:
        swipe = json.loads(line)
    except ValueError:
        continue
    word, points = re.sub("[^a-z]", "", swipe["word"].lower()), swipe["data"]
    if not word or not isinstance(points, list) or len(points) < 2 or swipe.get("distance", 0) > 1000:
        continue
    key, height = swipe["canvas_width"] / 10, swipe["canvas_height"]
    print(word, swipe["session"][-8:], swipe.get("word_idx", -1), f"{height / 3 / key:.3f}",
          " ".join(f"{p['x'] * 10:.3f},{p['y'] * height / key:.3f}" for p in points), sep="\t")

# `bare3_v183_repo` — a store declaring the bare `3` (pre-split counter), one commit

Built 2026-12-18 by the real `oo v0.183.0` binary (tag build at
`/home/gali/nlang-baselines/v0.183.0-verify`, not in version control), by the
steps `a_store_you_did_not_write_probe_test` r3 took through this engine
before Q-185. `oo_dir/` is the repo's `.oo/`, stored under another name
because `.oo` is ignored.

    oo init
    mkdir -p .oo/objects; printf '3\n' > .oo/format; rm -f .oo/objects.format
    : > .oo/objects/.legacy-fixture-anchor
    oo evolve u.n
    oo commit -m "legacy probe"

    format          3 (bare; no objects.format)
    commit (HEAD)   hash:sha256:v1:d99fcf7820b3bfc67ab2a84deae6b23792d2f4546d6c965beb5b27265765eea9

Why it exists: Q-185 (ruling 8) refuses every write to a store below
encoding 12, and `oo migrate` does not advance encoding 3, so a current
engine cannot write this store; the probe reads it from here.

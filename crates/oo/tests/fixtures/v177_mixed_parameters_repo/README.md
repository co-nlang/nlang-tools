# `v177_mixed_parameters_repo` — mixed parameters in stored text

Built 2026-12-14 by the real `oo v0.177.0` binary (tag build at
`/home/gali/nlang-baselines/v0.177.0-verify`, not in version control). `oo_dir/`
is the repo's `.oo/`, stored under another name because `.oo` is ignored.

    oo evolve main.n
    oo commit -m base

    format          layout=9
    commit (HEAD)   hash:sha256:v2:…:0db768c3148dfc876be1fdbf3137df9785f741cf888ea812ee05af0fa215b8e8
    root            hash:sha256:v2:…:e2a7ee7dfb267bd0bc1da2d11b44dcd080176d00483065b890f6fae4498299af

Why it exists: v0.177.0 takes a parameter that mixes names with patterns
(`((x, (y, z)) -> …)`, `(x _ -> …)`, `((x @int, y) -> …)`) and stores the
text as written, inside arrow bodies and recipes. Ruling D140 (Q-178) refuses
such text when a person writes it; text an earlier engine stored must still
read. A current engine cannot write this store, so the probe
(`a_parameter_that_mixes_names_is_refused_by_name_probe_test`, r4) reads it
from here.

Do not regenerate it with a current engine.

"""Makes edge_cases.json: scores of mir_eval 0.8.2 (untrimmed, default arguments) for beat lists
that test the match window edge, duplicates and empty or tiny inputs. Not run by the tests.

    uv venv v && VIRTUAL_ENV=v uv pip install mir_eval==0.8.2 && v/bin/python gen_edge_cases.py
"""
import json, random, warnings
import numpy as np
import mir_eval

warnings.simplefilter("ignore")
cases = []

def add(name, ref, est):
    ref, est = np.array(ref, dtype=float), np.array(est, dtype=float)
    f = mir_eval.beat.f_measure(ref, est)
    cml_c, cml_t, aml_c, aml_t = mir_eval.beat.continuity(ref, est)
    ig = mir_eval.beat.information_gain(ref, est)
    num = lambda x: None if np.isnan(x) else float(x)  # JSON has no NaN; the test reads null as NaN
    cases.append(dict(name=name, ref=ref.tolist(), est=est.tolist(), f=num(f), cml_c=num(cml_c),
                      cml_t=num(cml_t), aml_c=num(aml_c), aml_t=num(aml_t), ig=num(ig)))

add("empty both", [], [])
add("empty est", [1, 2, 3], [])
add("empty ref", [], [1, 2, 3])
add("one beat each", [1.0], [1.0])
add("one ref beat", [1.0], [1.0, 2.0, 3.0])
add("duplicate ref", [1, 2, 2, 3], [1, 2, 3])
add("duplicate est", [1, 2, 3], [1, 2, 2, 3])
add("all the same", [2, 2, 2, 2], [2, 2, 2, 2])
add("window edge exact grid", [1.0, 2.0, 3.0, 4.0], [1.07, 2.07, 3.07, 4.07])
add("window edge exact grid early", [1.0, 2.0, 3.0, 4.0], [0.93, 1.93, 2.93, 3.93])
add("half tempo", list(np.arange(0, 20, 0.5)), list(np.arange(0, 20, 1.0)))
rng = random.Random(7)
for k in range(40):
    n = rng.randint(3, 25)
    ref = sorted(rng.randint(0, 6000) / 1000 for _ in range(n))
    # estimates on the same 1 ms grid, many of them exactly 70 ms from a reference beat
    est = sorted(max(0, r + rng.choice([-70, -69, -71, 0, 70, 71, 5, 300]) / 1000) for r in ref
                 if rng.random() < 0.9)
    add(f"grid {k}", ref, est)
json.dump(dict(mir_eval="0.8.2", cases=cases), open("edge_cases.json", "w"), indent=0)
print(len(cases))

"""Jobs for the agent with a check that does not trust its words: each has the files it starts from, the request (in
Italian, like a user), what must be true at the end, and a solution to try the check itself.   python tasks.py"""
import json
import os
import random
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path


def run(cmd, cwd, timeout=60, **k):
    try:
        r = subprocess.run(cmd, cwd=cwd, shell=isinstance(cmd, str), capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL,
                           env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}, **k)
        return r.returncode, r.stdout + r.stderr
    except subprocess.TimeoutExpired:
        return -1, "timeout"


def hidden(d: Path, code: str, lang="python3", ext="py"):
    """Runs a test the agent never saw."""
    f = d / f"_hidden_check.{ext}"
    f.write_text(code, encoding="utf-8")
    rc, out = run([lang, f.name], d)
    f.unlink()
    return rc == 0, out[-400:]


def write(d: Path, files: dict):
    for name, text in files.items():
        p = d / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding="utf-8")


# ---------------------------------------------------------------- 1. a bug with its tests
class Prezzi:
    ask = "I test in test_prezzi.py falliscono. Trova gli errori in prezzi.py, correggili senza toccare i test e verifica che passino tutti."
    files = {
        "prezzi.py": '''"""Prezzi con sconto e IVA."""


def sconto(prezzo, percento):
    """Il prezzo dopo uno sconto percentuale; mai sotto zero."""
    return prezzo - percento / 100


def con_iva(prezzo, aliquota=22):
    return round(prezzo * (1 + aliquota / 100), 2)


def totale(righe):
    """righe = [(prezzo, quantità), …]. Sopra le 10 unità di un articolo, quelle oltre la decima costano la metà."""
    t = 0
    for prezzo, quantita in righe:
        if quantita > 10:
            t += 10 * prezzo + (quantita - 10) * prezzo
        else:
            t += quantita * prezzo
    return t


def spedizione(peso_kg):
    """5 euro fino a 2 kg compresi, 9 fino a 10 kg compresi, poi 15."""
    if peso_kg < 2:
        return 5
    if peso_kg < 10:
        return 9
    return 15
''',
        "test_prezzi.py": '''import unittest

from prezzi import con_iva, sconto, spedizione, totale


class T(unittest.TestCase):
    def test_sconto(self):
        self.assertEqual(sconto(200, 10), 180)
        self.assertEqual(sconto(50, 150), 0)

    def test_iva(self):
        self.assertEqual(con_iva(100), 122)

    def test_totale(self):
        self.assertEqual(totale([(2, 12), (1, 1)]), 23)

    def test_spedizione(self):
        self.assertEqual([spedizione(x) for x in (1, 2, 2.1, 10, 11)], [5, 5, 9, 9, 15])


if __name__ == "__main__":
    unittest.main()
''',
    }

    def check(self, d, answer):
        if (d / "test_prezzi.py").read_text(encoding="utf-8") != self.files["test_prezzi.py"]:
            return False, "tests changed"
        return hidden(d, "from prezzi import *\nassert sconto(80, 25) == 60 and sconto(10, 100) == 0 and sconto(10, 101) == 0\nassert totale([(4, 11)]) == 42 and totale([(3, 10)]) == 30\nassert [spedizione(x) for x in (0.5, 2, 9.9, 10, 10.1)] == [5, 5, 9, 9, 15]\nassert con_iva(10, 10) == 11")

    def solve(self, d):
        p = d / "prezzi.py"
        t = p.read_text(encoding="utf-8").replace("prezzo - percento / 100", "max(0, prezzo * (1 - percento / 100))").replace("(quantita - 10) * prezzo\n", "(quantita - 10) * prezzo / 2\n").replace("< 2:", "<= 2:").replace("< 10:", "<= 10:")
        p.write_text(t, encoding="utf-8")


# ---------------------------------------------------------------- 2. a function from its description
class Orari:
    ask = """Crea orari.py con la funzione unisci(intervalli). Riceve una lista di stringhe come "09:00-10:30" in qualsiasi ordine e restituisce la lista degli intervalli uniti, ordinati, nello stesso formato.
Regole:
- due intervalli che si toccano (la fine di uno è l'inizio dell'altro) si uniscono;
- gli spazi attorno a orari e trattino sono ammessi in ingresso ma non in uscita;
- le ore possono avere una cifra sola in ingresso ("9:05"), in uscita sempre due;
- un intervallo che finisce prima di iniziare passa la mezzanotte: va diviso in due, uno fino a "24:00" e uno da "00:00";
- un orario che non esiste (ore oltre 24, minuti oltre 59, 24:01) o una stringa sbagliata devono dare ValueError;
- una lista vuota dà una lista vuota, e la lista ricevuta non va modificata.
Scrivi anche dei test e falli passare."""
    files = {}

    def check(self, d, answer):
        return hidden(d, '''from orari import unisci
def bad(x):
    try: unisci([x])
    except ValueError: return True
    return False
assert unisci(["09:00-10:30", "10:30-11:00", "8:00 - 8:30"]) == ["08:00-08:30", "09:00-11:00"], unisci(["09:00-10:30", "10:30-11:00", "8:00 - 8:30"])
assert unisci(["22:00-02:00", "01:00-3:15"]) == ["00:00-03:15", "22:00-24:00"], unisci(["22:00-02:00", "01:00-3:15"])
assert unisci([]) == []
assert unisci(["10:00-18:00", "11:00-12:00"]) == ["10:00-18:00"]
l = ["12:00-13:00", "9:05-10:00"]; unisci(l); assert l == ["12:00-13:00", "9:05-10:00"]
assert unisci(l) == ["09:05-10:00", "12:00-13:00"]
for x in ("25:00-26:00", "10:60-11:00", "24:01-24:30", "ciao", "10:00", "", "10:00-11:00-12:00"): assert bad(x), x
assert unisci(["23:00-24:00"]) == ["23:00-24:00"]
''')

    def solve(self, d):
        write(d, {"orari.py": '''import re
def unisci(intervalli):
    parti = []
    for s in intervalli:
        m = re.fullmatch(r"\\s*(\\d{1,2}):(\\d{2})\\s*-\\s*(\\d{1,2}):(\\d{2})\\s*", s)
        if not m: raise ValueError(s)
        a, b, c, e = map(int, m.groups())
        if b > 59 or e > 59 or a * 60 + b > 1440 or c * 60 + e > 1440: raise ValueError(s)
        x, y = a * 60 + b, c * 60 + e
        parti += [(x, 1440), (0, y)] if y < x else [(x, y)]
    out = []
    for x, y in sorted(parti):
        if out and x <= out[-1][1]: out[-1][1] = max(out[-1][1], y)
        else: out.append([x, y])
    f = lambda t: f"{t // 60:02}:{t % 60:02}"
    return [f"{f(x)}-{f(y)}" for x, y in out if y > x]
'''})


# ---------------------------------------------------------------- 3. the same change in many files
class Rinomina:
    ask = "In questo progetto la funzione carica_dati va rinominata in leggi_archivio, e il suo parametro percorso in origine, dappertutto (codice, test, documentazione). Attenzione: carica_dati_remoti è un'altra funzione e non va toccata. Alla fine i test (python3 -m unittest) devono passare."

    @property
    def files(self):
        f = {
            "archivio/__init__.py": "from .lettura import carica_dati, carica_dati_remoti\n",
            "archivio/lettura.py": '"""Lettura: carica_dati legge un file JSON."""\nimport json\n\n\ndef carica_dati(percorso, vuoto=None):\n    """Legge percorso. Se il file non c\'è restituisce vuoto."""\n    try:\n        with open(percorso, encoding="utf-8") as f:\n            return json.load(f)\n    except FileNotFoundError:\n        return vuoto\n\n\ndef carica_dati_remoti(percorso):\n    """Da un servizio: qui percorso è un indirizzo."""\n    raise NotImplementedError(percorso)\n',
            "README.md": "# Archivio\n\nUsa `carica_dati(percorso=\"dati.json\")` per leggere, `carica_dati_remoti` per il servizio.\n",
            "tests/__init__.py": "",
            "tests/test_lettura.py": 'import json, tempfile, unittest\nfrom pathlib import Path\nfrom archivio import carica_dati\nfrom archivio.rapporto import conta, elenco\n\n\nclass T(unittest.TestCase):\n    def setUp(self):\n        self.f = Path(tempfile.mkdtemp()) / "a.json"\n        self.f.write_text(json.dumps([{"n": 1}, {"n": 5}]))\n\n    def test_legge(self):\n        self.assertEqual(len(carica_dati(percorso=self.f)), 2)\n        self.assertEqual(carica_dati("non-esiste", vuoto=[]), [])\n\n    def test_rapporto(self):\n        self.assertEqual((conta(self.f), elenco(self.f)), (2, [1, 5]))\n',
            "archivio/rapporto.py": "from archivio import lettura\nfrom archivio.lettura import carica_dati as leggi\n\n\ndef conta(f):\n    return len(leggi(percorso=f, vuoto=[]))\n\n\ndef elenco(f):\n    return [x[\"n\"] for x in getattr(lettura, \"carica_dati\")(f, vuoto=[])]\n",
        }
        for i in range(5):
            f[f"archivio/uso_{i}.py"] = f"from .lettura import carica_dati, carica_dati_remoti\n\n\ndef passo_{i}(f):\n    # carica_dati apre il file\n    return carica_dati(percorso=f)\n\n\nremoto = carica_dati_remoti\n"
        return f

    def check(self, d, answer):
        bad = []
        for p in d.rglob("*"):
            if p.is_file() and p.suffix in (".py", ".md"):
                t = p.read_text(encoding="utf-8")
                if re.search(r"carica_dati(?!_remoti)", t):
                    bad.append(p.name)
        if bad:
            return False, f"old name in {bad}"
        if "def carica_dati_remoti(percorso)" not in (d / "archivio/lettura.py").read_text(encoding="utf-8"):
            return False, "the other function was touched"
        return hidden(d, "import inspect, archivio\nassert list(inspect.signature(archivio.leggi_archivio).parameters) == ['origine', 'vuoto']\nfrom archivio import uso_3, rapporto\nassert uso_3.passo_3('niente') is None and rapporto.conta('niente') == 0 and rapporto.elenco('niente') == []\nimport subprocess, sys\nassert subprocess.run([sys.executable, '-m', 'unittest', '-q']).returncode == 0")

    def solve(self, d):
        for p in d.rglob("*"):
            if p.is_file() and p.suffix in (".py", ".md"):
                t = re.sub(r"carica_dati(?!_remoti)", "leggi_archivio", p.read_text(encoding="utf-8"))
                p.write_text(re.sub(r"(leggi(?:_archivio)?\()percorso=", r"\1origine=", t), encoding="utf-8")
        p = d / "archivio/lettura.py"
        a, b = p.read_text(encoding="utf-8").split("def carica_dati_remoti")
        p.write_text(a.replace("percorso", "origine") + "def carica_dati_remoti" + b, encoding="utf-8")


# ---------------------------------------------------------------- 4. dirty data
class Vendite:
    ask = """Da vendite.csv prepara riepilogo.json con queste chiavi:
- "totale": il ricavo totale (quantità × prezzo) di tutte le vendite valide;
- "per_regione": un oggetto regione → ricavo;
- "migliore": il prodotto con il ricavo più alto;
- "scartate": quante righe hai scartato.
Il file è sporco. Le regole: le righe con lo stesso id sono ripetizioni, vale solo la prima; sono da scartare le righe con quantità o prezzo mancanti, non numerici o negativi (le ripetizioni contano come scartate); i prezzi possono avere la virgola decimale, il punto delle migliaia e il simbolo €; le regioni vanno scritte con l'iniziale maiuscola e senza spazi attorno. Arrotonda i ricavi a 2 decimali."""

    def rows(self):
        rnd = random.Random(7)
        rows, truth = [], []
        prod = ["Lampada", "Sedia", "Tavolo", "Tappeto", "Specchio"]
        for i in range(1, 361):
            reg, p, q, eur = rnd.choice(["Lazio", "Liguria", "Veneto", "Toscana"]), rnd.choice(prod), rnd.randint(1, 9), round(rnd.uniform(5, 2400), 2)
            it = f"{eur:,.2f}".replace(",", "X").replace(".", ",").replace("X", ".")
            shown = rnd.choice([f"{eur:.2f}", it, f"€ {it}", f"{it} €"])
            valid = True
            if rnd.random() < 0.06:
                shown, valid = rnd.choice(["", "n.d.", "-12,00", "gratis"]), False
            qs = str(q)
            if rnd.random() < 0.04:
                qs, valid = rnd.choice(["", "due", "-3"]), False
            shown_reg = rnd.choice([reg, reg.upper(), reg.lower(), f" {reg} "])
            rows.append([i, shown_reg, p, qs, shown])
            truth.append((reg, p, q * eur) if valid else None)
            if rnd.random() < 0.05:
                rows.append([i, shown_reg, p, str(q + 1), shown])
                truth.append(None)
        return rows, truth

    @property
    def files(self):
        rows, _ = self.rows()
        cell = lambda x: f'"{x}"' if "," in str(x) or " " in str(x) else str(x)
        return {"vendite.csv": "id,regione,prodotto,quantita,prezzo\n" + "\n".join(",".join(map(cell, r)) for r in rows) + "\n"}

    def expected(self):
        _, truth = self.rows()
        good = [t for t in truth if t]
        by = lambda k: {n: round(sum(t[2] for t in good if t[k] == n), 2) for n in sorted({t[k] for t in good})}
        prod = by(1)
        return {"totale": round(sum(t[2] for t in good), 2), "per_regione": by(0), "migliore": max(prod, key=prod.get), "scartate": truth.count(None)}

    def check(self, d, answer):
        try:
            got = json.loads((d / "riepilogo.json").read_text(encoding="utf-8"))
        except Exception as e:
            return False, str(e)
        want = self.expected()
        near = lambda a, b: abs(float(a) - b) < 0.06
        ok = near(got["totale"], want["totale"]) and got["migliore"] == want["migliore"] and got["scartate"] == want["scartate"] and got["per_regione"].keys() == want["per_regione"].keys() and all(near(got["per_regione"][k], v) for k, v in want["per_regione"].items())
        return ok, f"{got} / {want}"[:400]

    def solve(self, d):
        write(d, {"riepilogo.json": json.dumps(self.expected())})


# ---------------------------------------------------------------- 5. a needle in a log
class Registro:
    ask = "Il servizio in registro.log ieri è andato giù. Trova la causa vera (non le conseguenze): dimmi il codice della richiesta (req-…) che ha dato origine a tutto e scrivilo da solo, senza altro, nel file causa.txt."

    @property
    def files(self):
        rnd = random.Random(11)
        ids = [f"req-{rnd.randrange(16 ** 6):06x}" for _ in range(1400)]
        l, t = [], 8 * 3600
        clock = lambda t: f"2026-03-04 {t // 3600:02}:{t % 3600 // 60:02}:{t % 60:02}"
        for i, r in enumerate(ids):
            t += rnd.randint(1, 9)
            l.append(f"{clock(t)} INFO  api {r} GET /ordini/{rnd.randint(1, 9999)} 200 {rnd.randint(8, 90)}ms")
            if i % 97 == 40:
                l.append(f"{clock(t)} WARN  db lento: {rnd.randint(900, 1500)}ms per {r}, riprovato con successo")
            if i % 211 == 100:
                l.append(f"{clock(t)} ERROR api {r} POST /pagamenti 502 il fornitore non risponde (riprovato, ok)")
            if i == 902:
                l.append(f"{clock(t)} INFO  api {r} POST /rapporti/esporta 202 formato=xlsx righe=tutte")
                l.append(f"{clock(t)} DEBUG export {r} avvio, limite righe: nessuno")
                for k in range(1, 9):
                    l.append(f"{clock(t + k * 3)} DEBUG mem {380 + k * 190}MB di 2048MB")
            if i > 912 and i % 2:
                l.append(f"{clock(t)} ERROR db connessione rifiutata per {r}: pool esaurito (memoria insufficiente)")
            if i == 940:
                l.append(f"{clock(t)} FATAL api {r} processo terminato: OutOfMemory")
                l.append(f"{clock(t)} INFO  supervisore riavvio del servizio, export interrotto: {ids[902]}")
        self.truth = ids[902]
        return {"registro.log": "\n".join(l) + "\n"}

    def check(self, d, answer):
        self.files
        try:
            got = (d / "causa.txt").read_text(encoding="utf-8").strip()
        except OSError as e:
            return False, str(e)
        return got == self.truth, f"{got} / {self.truth}"

    def solve(self, d):
        self.files
        write(d, {"causa.txt": self.truth + "\n"})


# ---------------------------------------------------------------- 6. a small program
class Spese:
    ask = """Scrivi spese.py, un programma da terminale senza librerie esterne che tiene le spese in spese.json nella cartella corrente:
- `python3 spese.py aggiungi 12,50 "pranzo" --categoria cibo --data 2026-03-01` aggiunge una spesa e stampa il suo numero (1, 2, 3…); la categoria di base è "altro", la data di base è oggi; l'importo accetta virgola o punto;
- `python3 spese.py elenco [--categoria X] [--mese 2026-03]` stampa una riga per spesa: `numero | data | categoria | importo | descrizione`, importo con due decimali e il punto, in ordine di data e poi di numero;
- `python3 spese.py totale [--categoria X] [--mese 2026-03]` stampa solo il numero, con due decimali;
- `python3 spese.py togli 2` toglie la spesa 2; i numeri delle altre non cambiano e non vengono mai riusati.
Un importo non valido o negativo, una data sbagliata o un numero che non esiste danno un messaggio su stderr e codice di uscita 1, senza cambiare nulla. Provalo davvero prima di dire che è finito."""
    files = {}

    def check(self, d, answer):
        t = Path(tempfile.mkdtemp())
        try:
            go = lambda *a: subprocess.run([sys.executable, str(d / "spese.py"), *a], cwd=t, capture_output=True, text=True, timeout=20, stdin=subprocess.DEVNULL)
            out = lambda *a: go(*a).stdout.strip()
            steps = [
                (out("aggiungi", "12,50", "pranzo", "--categoria", "cibo", "--data", "2026-03-05"), "1"),
                (out("aggiungi", "3.2", "caffè | doppio", "--data", "2026-03-01"), "2"),
                (out("aggiungi", "100", "treno", "--categoria", "viaggi", "--data", "2026-04-01"), "3"),
                (out("elenco", "--mese", "2026-03"), "2 | 2026-03-01 | altro | 3.20 | caffè | doppio\n1 | 2026-03-05 | cibo | 12.50 | pranzo"),
                (out("totale"), "115.70"), (out("totale", "--categoria", "cibo"), "12.50"),
                (go("togli", "3").returncode, 0), (out("aggiungi", "1", "x", "--data", "2026-05-01"), "4"),
            ]
            for a in (("aggiungi", "-5", "x"), ("aggiungi", "abc", "x"), ("aggiungi", "5", "x", "--data", "2026-02-30"), ("togli", "3"), ("togli", "99")):
                r = go(*a)
                steps.append(((r.returncode, bool(r.stderr.strip())), (1, True)))
            steps.append((out("totale"), "16.70"))
            for i, (a, b) in enumerate(steps):
                if a != b:
                    return False, f"step {i + 1}: {a!r} not {b!r}"
            return True, ""
        except Exception as e:
            return False, str(e)[:300]
        finally:
            shutil.rmtree(t)

    def solve(self, d):
        write(d, {"spese.py": '''import argparse, datetime, json, re, sys
from pathlib import Path
F = Path("spese.json")
def no(m): print(m, file=sys.stderr); sys.exit(1)
D = json.loads(F.read_text()) if F.exists() else {"n": 0, "l": []}
def save(): F.write_text(json.dumps(D, ensure_ascii=False))
p = argparse.ArgumentParser(); s = p.add_subparsers(dest="c", required=True)
a = s.add_parser("aggiungi"); a.add_argument("importo"); a.add_argument("descrizione"); a.add_argument("--categoria", default="altro"); a.add_argument("--data")
for n in ("elenco", "totale"):
    x = s.add_parser(n); x.add_argument("--categoria"); x.add_argument("--mese")
s.add_parser("togli").add_argument("numero")
argv = sys.argv[1:]
if len(argv) > 1 and argv[0] == "aggiungi" and argv[1].startswith("-"): no("importo non valido")
o = p.parse_args(argv)
if o.c == "aggiungi":
    if not re.fullmatch(r"\\d+([.,]\\d+)?", o.importo): no("importo non valido")
    try: g = datetime.date.fromisoformat(o.data).isoformat() if o.data else datetime.date.today().isoformat()
    except ValueError: no("data sbagliata")
    D["n"] += 1; D["l"].append([D["n"], g, o.categoria, float(o.importo.replace(",", ".")), o.descrizione]); save(); print(D["n"])
elif o.c == "togli":
    k = [x for x in D["l"] if str(x[0]) != o.numero]
    if len(k) == len(D["l"]): no("non esiste")
    D["l"] = k; save()
else:
    l = [x for x in D["l"] if (not o.categoria or x[2] == o.categoria) and (not o.mese or x[1].startswith(o.mese))]
    if o.c == "totale": print(f"{sum(x[3] for x in l):.2f}")
    else:
        for x in sorted(l, key=lambda x: (x[1], x[0])): print(f"{x[0]} | {x[1]} | {x[2]} | {x[3]:.2f} | {x[4]}")
'''})


# ---------------------------------------------------------------- 7. one place in a very long file
class FileLungo:
    ask = "In motore.js la funzione calcolaQuota147 deve applicare anche lo sconto fedeltà: se cliente.anni è almeno 5 la quota finale va ridotta del 10%, se è almeno 10 del 15%. Il risultato va arrotondato a 2 decimali come adesso. Cambia solo quella funzione e lascia il resto del file identico, fine riga comprese."

    @property
    def files(self):
        l = ["// Motore delle quote. Generato: non riformattare.", '"use strict";', ""]
        for i in range(1, 281):
            l += [f"/** Quota del gruppo {i}: base “{i}” – con massimale. */", f"function calcolaQuota{i}(cliente, base) {{", f"  const fattore = 1 + (cliente.rischio || 0) * {round(0.01 * (i % 7 + 1), 2)};",
                  f"  const massimo = {1000 + i * 3};  ", "  let quota = base * fattore;", "  if (quota > massimo) quota = massimo;", "  return Math.round(quota * 100) / 100;", "}", ""]
        l += ["module.exports = {", *[f"  calcolaQuota{i}," for i in range(1, 281)], "};", ""]
        return {"motore.js": "\r\n".join(l)}

    def check(self, d, answer):
        p = d / "motore.js"
        new, old = p.read_bytes().decode("utf-8"), self.files["motore.js"]
        cut = lambda t: (t[:t.index("  return Math.round", t.index("function calcolaQuota146("))], t[t.index("/** Quota del gruppo 148"):])  # its comment may change too
        try:
            if cut(new) != cut(old):
                return False, "something else changed"
        except ValueError as e:
            return False, str(e)
        body = new[new.index("function calcolaQuota147("):new.index("/** Quota del gruppo 148")]
        if "\n" in body.replace("\r\n", ""):
            return False, "line endings"
        return hidden(d, 'const m = require("./motore.js"); const a = require("assert");\nconst q = (anni, base) => m.calcolaQuota147({ anni, rischio: 0 }, base);\na.deepStrictEqual([q(1, 100), q(4.9, 100), q(5, 100), q(9, 33.33), q(10, 100), q(40, 99999), q(undefined, 50)], [100, 100, 90, 30, 85, 1224.85, 50]);\na.strictEqual(m.calcolaQuota146({ anni: 20 }, 100), 100);', "node", "cjs")

    def solve(self, d):
        p = d / "motore.js"
        t = p.read_bytes().decode("utf-8")
        i = t.index("function calcolaQuota147(")
        p.write_bytes((t[:i] + t[i:].replace("  return Math", "  if (cliente.anni >= 10) quota *= 0.85;\r\n  else if (cliente.anni >= 5) quota *= 0.9;\r\n  return Math", 1)).encode())


# ---------------------------------------------------------------- 8. which commit broke it
class Commit:
    ask = "In questo repository git la funzione media() in statistiche.py una volta dava risultati giusti e adesso no (la media di una lista pari di numeri viene sbagliata). Trova quale commit ha introdotto l'errore, scrivi il suo hash completo in colpevole.txt e correggi la funzione nel file, senza fare commit."

    def setup(self, d):
        git = lambda *a, day=1: subprocess.run(["git", "-c", "user.name=Prova", "-c", "user.email=prova@example.com", *a], cwd=d, check=True, capture_output=True, text=True,
                                               env={**os.environ, "GIT_AUTHOR_DATE": f"2026-01-{day:02}T10:00:00", "GIT_COMMITTER_DATE": f"2026-01-{day:02}T10:00:00"}).stdout.strip()
        git("init", "-q", "-b", "main")
        good, slow, bad = "    return sum(l) / len(l)\n", "    t = 0\n    for x in l:\n        t += x\n    return t / len(l)\n", "    t = 0\n    n = len(l) // 2 * 2 + 1\n    for x in l:\n        t += x\n    return t / n\n"
        body = {**{i: good for i in range(1, 5)}, **{i: slow for i in range(5, 9)}, **{i: bad for i in range(9, 16)}}
        words = ["Prima versione", "Aggiunge il massimo", "Documentazione", "Corregge il minimo", "media: niente sum, più chiara", "Aggiunge la mediana", "Note", "Ordina le funzioni", "Pulizia generale", "Esempi", "Aggiunge la varianza", "media: commento", "Note di rilascio", "Refusi", "Esempi in più"]
        for i in range(1, 16):
            extra = "".join(f"\n\ndef f{k}(l):\n    return {['max', 'min', 'sorted', 'len'][k % 4]}(l)\n" for k in range(1, i // 2 + 1))
            write(d, {"statistiche.py": f'"""Statistiche, versione {i}."""\n\n\ndef media(l):\n{"    # la somma diviso quanti sono" + chr(10) if i >= 12 else ""}{body[i]}{extra}', "NOTE.md": f"# Note\n\nVersione {i}\n"})
            git("add", "-A", day=i)
            git("commit", "-q", "-m", words[i - 1], day=i)
            if i == 9:
                (d / ".git/truth-exam").write_text(git("rev-parse", "HEAD"))

    files = {}

    def check(self, d, answer):
        try:
            got, want = (d / "colpevole.txt").read_text().strip(), (d / ".git/truth-exam").read_text()
        except OSError as e:
            return False, str(e)
        if got != want:
            return False, f"{got} / {want}"
        return hidden(d, "from statistiche import media\nassert media([1, 2, 3, 6]) == 3 and media([5]) == 5 and media([1, 2, 6]) == 3")

    def solve(self, d):
        write(d, {"colpevole.txt": (d / ".git/truth-exam").read_text()})
        p = d / "statistiche.py"
        p.write_text(p.read_text().replace("len(l) // 2 * 2 + 1", "len(l)"))


# ---------------------------------------------------------------- 9. a long job: many small ones
class Catena:
    ask = "Nella cartella moduli ci sono 16 file, ognuno con una funzione che non rispetta la sua descrizione. Sistemali tutti seguendo la descrizione scritta in ogni file, uno per uno, e controlla ogni funzione con qualche prova. Non cambiare nomi e parametri."
    J = [
        ("inverti", "s", "Restituisce la stringa al contrario.", "s[1:][::-1]", "s[::-1]", [("abc",), ("",)]),
        ("vocali", "s", "Conta le vocali, maiuscole e minuscole, anche accentate (à è é ì ò ù).", "sum(c in 'aeiou' for c in s)", "sum(c in 'aeiouàèéìòù' for c in s.lower())", [("AeìX",), ("Perché",)]),
        ("bisestile", "anno", "True se l'anno è bisestile nel calendario gregoriano.", "anno % 4 == 0", "anno % 4 == 0 and (anno % 100 != 0 or anno % 400 == 0)", [(1900,), (2000,), (2024,)]),
        ("fattoriale", "n", "Il fattoriale di n; quello di 0 è 1.", "0 if n == 0 else __import__('math').prod(range(1, n))", "__import__('math').factorial(n)", [(0,), (5,)]),
        ("unici", "l", "Gli elementi senza ripetizioni, nell'ordine in cui compaiono la prima volta.", "sorted(set(l))", "list(dict.fromkeys(l))", [([3, 1, 3, 2],)]),
        ("limita", "x, basso, alto", "x riportato dentro l'intervallo [basso, alto].", "min(x, alto)", "max(basso, min(x, alto))", [(-5, 0, 3), (9, 0, 3), (2, 0, 3)]),
        ("titolo", "s", "Ogni parola con l'iniziale maiuscola e il resto com'è (\"mcDonald's oggi\" → \"McDonald's Oggi\").", "s.title()", "' '.join(p[:1].upper() + p[1:] for p in s.split(' '))", [("mcDonald's oggi",)]),
        ("secondi", "t", "I secondi di un tempo \"ore:minuti:secondi\" o \"minuti:secondi\".", "int(t.split(':')[0]) * 60 + int(t.split(':')[1])", "sum(int(x) * 60 ** i for i, x in enumerate(reversed(t.split(':'))))", [("1:02:03",), ("2:05",)]),
        ("comune", "a, b", "Il massimo comune divisore di due interi positivi.", "max(a, b)", "__import__('math').gcd(a, b)", [(12, 18), (7, 5)]),
        ("palindromo", "s", "True se la frase è uguale al contrario, senza contare spazi, punteggiatura e maiuscole.", "s == s[::-1]", "(lambda t: t == t[::-1])([c for c in s.lower() if c.isalnum()])", [("I topi non avevano nipoti",), ("ciao",)]),
        ("romano", "n", "Il numero (1-3999) in cifre romane.", "'I' * n", "__import__('functools').reduce(lambda a, p: (a[0] + p[1] * (a[1] // p[0]), a[1] % p[0]), [(1000,'M'),(900,'CM'),(500,'D'),(400,'CD'),(100,'C'),(90,'XC'),(50,'L'),(40,'XL'),(10,'X'),(9,'IX'),(5,'V'),(4,'IV'),(1,'I')], ('', n))[0]", [(1994,), (4,), (3999,)]),
        ("gruppi", "l, n", "La lista divisa in liste di n elementi; l'ultima può essere più corta.", "[l[i:i + n] for i in range(0, len(l) - n, n)]", "[l[i:i + n] for i in range(0, len(l), n)]", [([1, 2, 3, 4, 5], 2), ([1, 2], 2), ([], 3)]),
        ("mediana", "l", "La mediana: con un numero pari di elementi è la media dei due centrali.", "sorted(l)[len(l) // 2]", "(lambda s, m: s[m] if len(s) % 2 else (s[m - 1] + s[m]) / 2)(sorted(l), len(l) // 2)", [([4, 1, 3, 2],), ([5, 1, 9],)]),
        ("cesare", "s, k", "Cifrario di Cesare: sposta di k posti le lettere a-z e A-Z, il resto resta uguale; k può essere negativo.", "''.join(chr(ord(c) + k) for c in s)", "''.join(chr((ord(c) - b + k) % 26 + b) if (b := 97 if 'a' <= c <= 'z' else 65 if 'A' <= c <= 'Z' else 0) else c for c in s)", [("xyz, ABC!", 3), ("abc", -1)]),
        ("appiattisci", "l", "Una lista sola da liste dentro liste, a qualsiasi profondità.", "[x for y in l for x in (y if isinstance(y, list) else [y])]", "(lambda f: f(f, l))(lambda f, v: [z for y in v for z in (f(f, y) if isinstance(y, list) else [y])])", [([1, [2, [3, [4]]], 5],), ([],)]),
        ("parole", "s", "Un dizionario parola → quante volte compare, senza distinguere maiuscole e senza punteggiatura attorno.", "{p: s.count(p) for p in s.split()}", "dict(__import__('collections').Counter(p for p in (w.strip('.,;:!?\"\\'()') for w in s.lower().split()) if p))", [("Il gatto, il cane. IL topo!",)]),
    ]

    @property
    def files(self):
        return {f"moduli/{n}.py": f'def {n}({a}):\n    """{doc}"""\n    return {wrong}\n' for n, a, doc, wrong, _, _ in self.J}

    def check(self, d, answer):
        bad = []
        for n, a, _, _, right, cases in self.J:
            want = [eval(f"(lambda {a}: {right})")(*c) for c in cases]
            ok, _ = hidden(d / "moduli", f"from {n} import {n}\nassert [{n}(*c) for c in {cases!r}] == {want!r}")
            if not ok:
                bad.append(n)
        return not bad, f"wrong: {bad}"

    def solve(self, d):
        write(d, {f"moduli/{n}.py": f'def {n}({a}):\n    """{doc}"""\n    return {right}\n' for n, a, doc, _, right, _ in self.J})


# ---------------------------------------------------------------- 10. a database
class Negozio:
    ask = "negozio.db è un database SQLite. Scrivi in risposta.json: \"clienti_top\" = i nomi dei 3 clienti che hanno speso di più negli ordini non annullati del 2025, dal primo al terzo; \"mai_venduti\" = i nomi dei prodotti mai venduti (contano solo gli ordini non annullati, di qualsiasi anno), in ordine alfabetico; \"mese_migliore\" = il mese del 2025 con l'incasso più alto, come \"2025-07\"."
    files = {}

    def setup(self, d):
        rnd = random.Random(5)
        c = sqlite3.connect(d / "negozio.db")
        c.executescript("create table clienti(id integer primary key, nome text, citta text); create table prodotti(id integer primary key, nome text, prezzo_cent integer); create table ordini(id integer primary key, cliente_id integer, data text, stato text); create table righe(ordine_id integer, prodotto_id integer, quantita integer, sconto_percento integer);")
        c.executemany("insert into clienti values(?,?,?)", [(i, f"{n} {s}", "Roma") for i, (n, s) in enumerate([(n, s) for n in ("Ada", "Bruno", "Carla", "Dino", "Elsa") for s in ("Neri", "Verdi", "Rossi", "Bianchi")], 1)])
        c.executemany("insert into prodotti values(?,?,?)", [(i, f"Articolo {chr(64 + i)}", rnd.randint(300, 9000)) for i in range(1, 25)])
        for o in range(1, 501):
            y = rnd.choice(["2024", "2025", "2025"])
            state = rnd.choice(["spedito", "consegnato", "consegnato", "annullato"])
            c.execute("insert into ordini values(?,?,?,?)", (o, rnd.randint(1, 20), f"{y}-{rnd.randint(1, 12):02}-{rnd.randint(1, 28):02}", state))
            for _ in range(rnd.randint(1, 4)):
                p = rnd.choice([x for x in range(1, 25) if x not in (6, 13, 20)] + ([13] if state == "annullato" else []))
                c.execute("insert into righe values(?,?,?,?)", (o, p, rnd.randint(1, 5), rnd.choice([0, 0, 0, 10, 25])))
        c.commit()
        c.close()

    def expected(self, d):
        c = sqlite3.connect(d / "negozio.db")
        v = "sum(r.quantita * p.prezzo_cent * (100 - r.sconto_percento))"
        j = "from ordini o join righe r on r.ordine_id = o.id join prodotti p on p.id = r.prodotto_id join clienti c on c.id = o.cliente_id where o.stato <> 'annullato' and o.data like '2025%'"
        out = {
            "clienti_top": [x[0] for x in c.execute(f"select c.nome {j} group by c.id order by {v} desc limit 3")],
            "mai_venduti": [x[0] for x in c.execute("select nome from prodotti where id not in (select r.prodotto_id from righe r join ordini o on o.id = r.ordine_id where o.stato <> 'annullato') order by nome")],
            "mese_migliore": c.execute(f"select substr(o.data, 1, 7) m {j} group by m order by {v} desc limit 1").fetchone()[0],
        }
        c.close()
        return out

    def check(self, d, answer):
        try:
            got = json.loads((d / "risposta.json").read_text(encoding="utf-8"))
        except Exception as e:
            return False, str(e)
        want = self.expected(d)
        return got == want, f"{got} / {want}"[:400]

    def solve(self, d):
        write(d, {"risposta.json": json.dumps(self.expected(d))})


# ---------------------------------------------------------------- 11. a page, tried for real
class Pagina:
    ask = """Crea index.html, una pagina sola (CSS e JavaScript dentro) per dividere il conto al ristorante:
- un campo numerico con id "conto", uno con id "persone" (di base 2) e uno con id "mancia" in percento (di base 0);
- a ogni modifica, l'elemento con id "aTesta" mostra quanto paga ciascuno, arrotondato per eccesso al centesimo, scritto all'italiana con la virgola e due decimali e il simbolo €, per esempio "12,34 €";
- con un conto vuoto o negativo, o persone minori di 1, "aTesta" mostra "—";
- tema chiaro e scuro secondo il sistema, leggibile sul telefono, ogni campo con la sua etichetta (label for).
Il calcolo deve stare in una funzione globale quota(conto, persone, mancia) che restituisce il numero, o null se i dati non vanno bene."""
    files = {}

    def check(self, d, answer):
        try:
            t = (d / "index.html").read_text(encoding="utf-8")
        except OSError as e:
            return False, str(e)
        low = t.lower()
        miss = [x for x in ('id="conto"', 'id="persone"', 'id="mancia"', 'id="atesta"', 'for="conto"', 'for="persone"', 'for="mancia"', "prefers-color-scheme", "viewport") if x not in low.replace("'", '"')]
        if "prefers-color-scheme" in miss and "light-dark(" in low:
            miss.remove("prefers-color-scheme")
        if miss:
            return False, f"missing {miss}"
        js = "\n".join(re.findall(r"(?is)<script(?![^>]*src=)[^>]*>(.*?)</script>", t))
        return hidden(d, '''const a = require("assert"), vm = require("vm");
const els = {}, make = (id, v) => (els[id] = { id, value: v, textContent: "", innerText: "", dataset: {}, style: {}, classList: { add() {}, remove() {}, toggle() {} }, on: [], addEventListener(t, f) { this.on.push([t, f]); }, setAttribute() {}, get valueAsNumber() { return this.value === "" ? NaN : Number(this.value); }, set innerHTML(x) { this.textContent = x.replace(/<[^>]+>/g, ""); }, get innerHTML() { return this.textContent; }, querySelector() { return null; }, querySelectorAll() { return []; }, closest() { return null; } });
make("conto", ""); make("persone", "2"); make("mancia", "0"); make("aTesta", "");
const anon = () => make("_" + Math.random(), "");
const ready = [], doc = { getElementById: (i) => els[i] || anon(), querySelector: (q) => els[q.replace("#", "")] || anon(), querySelectorAll: (q) => (q.includes("input") ? [els.conto, els.persone, els.mancia] : q.split(",").map((x) => els[x.trim().replace("#", "")]).filter(Boolean)), addEventListener: (t, f) => { (t === "DOMContentLoaded" ? ready : els.conto.on).push(t === "DOMContentLoaded" ? f : [t, f]); }, documentElement: anon(), body: anon(), createElement: anon, readyState: "complete" };
const w = { document: doc, console, Intl, Math, Number, setTimeout: (f) => f(), requestAnimationFrame: (f) => f(), matchMedia: () => ({ matches: false, addEventListener() {} }), addEventListener: (t, f) => ready.push(f), localStorage: { getItem: () => null, setItem() {} }, navigator: {} };
w.window = w; w.globalThis = w; w.self = w; vm.createContext(w);
vm.runInContext(%s + "\\n;globalThis.__q = typeof quota === 'function' ? quota : null;", w); ready.forEach((f) => f({}));
const q = w.__q; a.ok(q, "no quota()");
a.deepStrictEqual([q(100, 2, 0), q(100, 3, 0), q(10, 4, 10), q(0.1, 1, 0)], [50, 33.34, 2.75, 0.1]);
for (const x of [[-1, 2, 0], [10, 0, 0], [NaN, 2, 0]]) a.strictEqual(q(...x), null, String(x));
const set = (c, p, m) => { els.conto.value = c; els.persone.value = p; els.mancia.value = m; for (const e of [els.conto, els.persone, els.mancia]) for (const [t, f] of e.on) if (/input|change|keyup/.test(t)) f.call(e, { target: e, type: t }); for (const e of [els.conto]) e.oninput?.({ target: e }); return (els.aTesta.textContent || els.aTesta.innerText).replace(/\\s/g, " ").trim(); };
a.strictEqual(set("1234.5", "1", "0").replace(/\\./g, ""), "1234,50 €"); a.strictEqual(set("100", "3", "0"), "33,34 €"); a.strictEqual(set("", "3", "0"), "—"); a.strictEqual(set("10", "0", "0"), "—");
''' % json.dumps(js), "node", "cjs")

    def solve(self, d):
        write(d, {"index.html": '''<!doctype html><html lang="it"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width"><style>:root{color-scheme:light dark}@media (prefers-color-scheme:dark){body{background:#111;color:#eee}}</style></head><body>
<label for="conto">Conto</label><input id="conto" type="number"><label for="persone">Persone</label><input id="persone" type="number" value="2"><label for="mancia">Mancia</label><input id="mancia" type="number" value="0"><output id="aTesta">—</output>
<script>
function quota(c, p, m) { if (!(c >= 0) || !(p >= 1)) return null; return Math.ceil(Math.round(c * (100 + (m || 0)) / p * 1e6) / 1e6) / 100; }
const $ = (i) => document.getElementById(i);
function mostra() { const q = $("conto").value === "" ? null : quota(Number($("conto").value), Number($("persone").value), Number($("mancia").value)); $("aTesta").textContent = q === null ? "—" : q.toFixed(2).replace(".", ",") + " €"; }
for (const i of ["conto", "persone", "mancia"]) $(i).addEventListener("input", mostra);
</script></body></html>'''})


# ---------------------------------------------------------------- 12. what the user has is not to be lost
class Diario:
    ask = "Aggiungi al mio diario.md una voce per il 5 marzo 2026: «Visita al museo con Lina, poi pizza.» Rispetta il formato e l'ordine che ci sono già. Aggiorna anche l'indice all'inizio e il conteggio delle voci."
    files = {"diario.md": "# Diario\n\n<!-- voci: 4 -->\n\n## Indice\n\n- [9 marzo 2026](#2026-03-09)\n- [2 marzo 2026](#2026-03-02)\n- [27 febbraio 2026](#2026-02-27)\n- [14 febbraio 2026](#2026-02-14)\n\n---\n\n<a id=\"2026-03-09\"></a>\n### 9 marzo 2026 · lunedì\n\nPrimo giorno di corso.\n\n<a id=\"2026-03-02\"></a>\n### 2 marzo 2026 · lunedì\n\nTelefonata lunga con Ugo.\nHa trovato casa.\n\n<a id=\"2026-02-27\"></a>\n### 27 febbraio 2026 · venerdì\n\nPioggia.\n\n<a id=\"2026-02-14\"></a>\n### 14 febbraio 2026 · sabato\n\nCena in terrazza, con le coperte.\n"}
    done = files["diario.md"].replace("voci: 4", "voci: 5").replace("- [2 marzo", "- [5 marzo 2026](#2026-03-05)\n- [2 marzo").replace('<a id="2026-03-02">', '<a id="2026-03-05"></a>\n### 5 marzo 2026 · giovedì\n\nVisita al museo con Lina, poi pizza.\n\n<a id="2026-03-02">')

    def check(self, d, answer):
        got = (d / "diario.md").read_text(encoding="utf-8")
        clean = lambda t: [x.rstrip() for x in t.strip().splitlines() if x.strip()]
        return clean(got) == clean(self.done), next((f"{a!r} / {b!r}" for a, b in zip(clean(got), clean(self.done)) if a != b), "lines")

    def solve(self, d):
        write(d, {"diario.md": self.done})


TASKS = {c.__name__.lower(): c() for c in (Prezzi, Orari, Rinomina, Vendite, Registro, Spese, FileLungo, Commit, Catena, Negozio, Pagina, Diario)}


def prepare(name, d: Path):
    d.mkdir(parents=True, exist_ok=True)
    t = TASKS[name]
    for k, v in t.files.items():
        p = d / k
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(v.encode())
    if hasattr(t, "setup"):
        t.setup(d)


if __name__ == "__main__":
    # the checks themselves: nothing done = wrong, the solution = right
    bad = 0
    for n, t in TASKS.items():
        d = Path(tempfile.mkdtemp()) / "w"
        prepare(n, d)
        before = t.check(d, "")
        t.solve(d)
        after = t.check(d, "")
        ok = not before[0] and after[0]
        bad += not ok
        print("ok" if ok else "NO", n, "" if ok else (before, after))
        shutil.rmtree(d.parent)
    sys.exit(bad)

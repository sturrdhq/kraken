"""How many programs a fuzzer works on at the same time: 3, or KRAKEN_FUZZ_JOBS. All fuzzers here use it, and compare.py too."""
import os

try: JOBS = max(1, int(os.environ.get('KRAKEN_FUZZ_JOBS') or 3))
except ValueError: raise SystemExit('KRAKEN_FUZZ_JOBS has to be a number')

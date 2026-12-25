; The run buttons next to `main` and next to each test. What they do is in `tasks.json`.

(source_file
  (function
    name: (identifier) @run
    (#eq? @run "main"))
  (#set! tag kraken-run))

; Zed puts the name in a command for the shell as it is here, so it needs its quotes.
(test
  "test" @run
  name: (string) @KRAKEN_TEST
  (#set! tag kraken-test))

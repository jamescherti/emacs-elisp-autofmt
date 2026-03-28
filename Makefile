# SPDX-License-Identifier: GPL-3.0-or-later

.DEFAULT_GOAL := build

PYTHON ?= python

ifdef USE_PORT_RUST
  ELISP_AUTOFMT_BIN ?= $(CURDIR)/port_rust/target/release/elisp-autofmt
  export ELISP_AUTOFMT_BIN
endif

build: FORCE  # Build the Rust port (release).
	cargo build --release --manifest-path=port_rust/Cargo.toml

test: FORCE  # Run the tests (Python, then Rust).
	$(MAKE) test_impl
	USE_PORT_RUST=1 $(MAKE) test_impl

test_impl: FORCE
	$(PYTHON) tests/test_full_compare.py
	$(PYTHON) tests/test_generate_defs.py
	$(PYTHON) tests/test_unit.py

overrides: FORCE  # Generate JSON from Python source.
	$(PYTHON) elisp-autofmt.overrides.json.py


check_mypy: FORCE
	mypy --strict elisp-autofmt.py elisp-autofmt-cmd.py tests/*.py

check_pylint: FORCE
	pylint elisp-autofmt.py elisp-autofmt-cmd.py --max-line-length=120 --output-format=parseable --reports=n \
		--disable=C0103,C0123,C0209,C0302,C0415,R0902,R0903,R0904,R0912,R0913,R0914,R0915,R0916,R0917,R1702,W0201,W0212,W0511

check_flake8: FORCE
	flake8 elisp-autofmt.py elisp-autofmt-cmd.py --max-line-length=120

format: FORCE  # Run rustfmt on the Rust port.
	find port_rust/src -name '*.rs' -exec rustfmt {} +
	autopep8 --in-place elisp-autofmt.py elisp-autofmt-cmd.py

check_ruff: FORCE
	ruff check elisp-autofmt.py elisp-autofmt-cmd.py

check_vulture: FORCE
	vulture elisp-autofmt.py elisp-autofmt-cmd.py

help: FORCE  # Print available targets and variables.
	@echo "Targets:"
	@echo "  build           Build the Rust port (release, default)."
	@echo "  test            Run the test suite."
	@echo "  overrides       Generate JSON from Python source."
	@echo "  check_mypy      Run mypy strict type checking."
	@echo "  check_pylint    Run pylint."
	@echo "  check_flake8    Run flake8."
	@echo "  check_ruff      Run ruff."
	@echo "  format          Run Rust & Python auto-formatting."
	@echo "  check_vulture   Run vulture (unused code detection)."
	@echo "  help            Print this help."
	@echo ""
	@echo "Variables:"
	@echo "  PYTHON           Python interpreter (default: python)."
	@echo "  USE_PORT_RUST    When set (e.g. USE_PORT_RUST=1), run tests"
	@echo "                   using the Rust port instead of Python."
	@echo "  ELISP_AUTOFMT_BIN  Path to the Rust binary, used when"
	@echo "                   USE_PORT_RUST is set (default:"
	@echo "                   port_rust/target/release/elisp-autofmt)."

FORCE:

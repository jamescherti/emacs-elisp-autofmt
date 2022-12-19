#!/usr/bin/env python3

"""
bash -c 'while true; do inotifywait -e close_write ./elisp-autofmt.el ./elisp-autofmt.py ; tput clear ./elisp-autofmt-cmd.py /src/emacs/mono-complete/mono-complete-backend-eglot.el; done'
"""

import sys
import os
import subprocess

from typing import (
    Tuple,
)

import pygments


EMACS_BIN = "emacs"

THIS_DIR = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__))))


def colorize_lisp(text):

    from pygments import highlight
    from pygments.lexers import get_lexer_by_name

    # Formatting the output to be sent to a terminal
    # Hence using Terminal256Formatter. Many other formatters
    from pygments.formatters import Terminal256Formatter, HtmlFormatter

    # Using my favorite style - monokai
    return (highlight(text, lexer=get_lexer_by_name("emacs-lisp"), formatter=Terminal256Formatter(style="monokai")))


def emacs_elisp_autofmt_file_as_str(
        filepath: str,
        fill_column: int,
) -> Tuple[int, bytes, bytes]:
    """
    Take a path and return a string representing the formatted text.
    """
    cmd = (
        EMACS_BIN,
        "--batch",
        "-l", os.path.join(THIS_DIR, "elisp-autofmt-native.el"),
        "-l", os.path.join(THIS_DIR, "elisp-autofmt.el"),
        filepath,
        "--eval", (
            "(progn"
            # The extension is `.data`, so the mode needs to be activated.
            "(setq buffer-undo-list t)"
            "(setq-local fill-column " + str(fill_column) + ")"
            "(setq fill-column 99)"
            "(elisp-autofmt-buffer)"
            "(princ (buffer-substring-no-properties (point-min) (point-max)))"
            ")"
        ),
    )

    completed_proc = subprocess.run(cmd, capture_output=True)
    return (completed_proc.returncode, completed_proc.stdout, completed_proc.stderr)


def main():
    for arg in sys.argv:
        if arg.endswith('.el'):
            returncode, stdout, stderr = emacs_elisp_autofmt_file_as_str(arg, 80)
            if returncode != 0:
                sys.stderr.write(stderr.decode('utf-8'))
                return
            if stderr:
                sys.stderr.write(stderr.decode('utf-8'))
            # print(returncode, stdout, stderr)
            #
            output = stdout.decode('utf-8')

            if pygments:
                output = colorize_lisp(output)

            sys.stdout.write(output)


if __name__ == '__main__':
    main()

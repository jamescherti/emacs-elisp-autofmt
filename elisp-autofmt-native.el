;;; elisp-autofmt-native.el --- ELisp auto-format (native) -*- lexical-binding: t -*-

;; SPDX-License-Identifier: GPL-3.0-or-later
;; Copyright (C) 2022  Campbell Barton

;; Author: Campbell Barton <ideasman42@gmail.com>

;; URL: https://codeberg.org/ideasman42/emacs-elisp-autofmt
;; Version: 0.1
;; Package-Requires: ((emacs "28.1"))

;;; Commentary:

;; Implements `elisp-autofmt-style' "native" style which indents and wrap lines
;; using native Emacs native indentation.

;;; Code:

;; ---------------------------------------------------------------------------
;; Internal Development Utilities

;; Use during development only.
(defconst elisp-autofmt-native--paranoid-sanity-checks nil)

(defconst elisp-autofmt-native--verbose-info nil)

(defun elisp-autofmt-native--printf (&rest args)
  "Debug printing using ARGS."
  (princ (apply #'format args)
         #'external-debugging-output))

;; ---------------------------------------------------------------------------
;; Internal Generic Utilities

(defmacro elisp-autofmt-native--with-advice (fn-orig where fn-advice &rest body)
  "Execute BODY with advice added WHERE using FN-ADVICE is added to FN-ORIG."
  (declare (indent 3))
  `(let ((fn-advice-var ,fn-advice))
     (unwind-protect (progn
                       (advice-add ,fn-orig ,where fn-advice-var)
                       ,@body)
       (advice-remove ,fn-orig fn-advice-var))))


;; ---------------------------------------------------------------------------
;; Internal Syntax Table Utilities

(defun elisp-autofmt-native--forward-sexp-with-limit (limit)
  "Move forward one sibling S-expression, within LIMIT."
  (let ((pos-init (point)))
    (condition-case _err
        (progn
          (forward-sexp)
          t)
      (error nil))

    (cond
     ((< limit (point))
      (goto-char pos-init)
      nil)
     ((eq pos-init (point))
      nil)
     (t
      t))))

(defun elisp-autofmt-native--next-sexp-with-limit-position (limit)
  "The position of the next sibling S-expression within LIMIT or LIMIT."
  (save-excursion
    (cond
     ((elisp-autofmt-native--forward-sexp-with-limit limit)
      (point))
     (t
      limit))))

(defun elisp-autofmt-native--backward-sexp-with-limit (limit)
  "Move backward one sibling S-expression, within LIMIT."
  (let ((pos-init (point)))
    (condition-case _err
        (progn
          (backward-sexp)
          t)
      (error nil))

    (cond
     ((< (point) limit)
      (goto-char pos-init)
      nil)
     ((eq pos-init (point))
      nil)
     (t
      t))))

(defun elisp-autofmt-native--is-comment-or-string (pt)
  "Is string or comment at PT."
  (let ((state (syntax-ppss pt)))
    (or (nth 3 state) (nth 4 state))))

(defun elisp-autofmt-native--syntax-prev-bracket (pt)
  "A version of `syntax-ppss' to match curly braces.
PT is typically the `(point)'."
  (let ((beg
         (ignore-errors
           (elt (syntax-ppss pt) 1))))
    beg))

(defun elisp-autofmt-native--syntax-find-end-from-beg (beg)
  "Return the end bracket matching BEG."
  ;; Note that `end' may be nil for un-matched brackets.
  ;; The caller must handle this case.
  (let ((end
         (ignore-errors
           (scan-sexps beg 1))))
    end))

(defsubst elisp-autofmt-native--search-forward-open-sexp (end)
  "Search forward syntax table for an opening bracket until END.
This has the same behavior as `search-forward'."
  (skip-syntax-forward "^(" (1- end))
  (cond
   ;; 4 is the code for opening brackets, see:
   ;; https://www.gnu.org/software/emacs/manual/html_node/elisp/Syntax-Table-Internals.html
   ((eq 4 (car (syntax-after (point))))
    (forward-char 1)
    t)
   (t
    nil)))

(defun elisp-autofmt-native--search-forward-open-sexp-only-code (end)
  "Search forward syntax table for an opening bracket until END.
This has the same behavior as `search-forward'."
  (skip-syntax-forward "^(" (1- end))
  (cond
   ;; 4 is the code for opening brackets, see:
   ;; https://www.gnu.org/software/emacs/manual/html_node/elisp/Syntax-Table-Internals.html
   ((eq 4 (car (syntax-after (point))))
    (forward-char 1)
    (or (null (elisp-autofmt-native--is-comment-or-string (point)))
        ;; Search again.
        (elisp-autofmt-native--search-forward-open-sexp-only-code end)))
   (t
    nil)))

(defun elisp-autofmt-native--fn-id-from-sexp-beg (beg)
  "Return the range of the symbol ID for the symbol name.
BEG should be at the S-expression bracket opening."
  (save-excursion
    (goto-char beg)
    (let ((eol (line-end-position)))
      (forward-char 1)
      (let ((ch (char-after (point))))
        (unless (memq ch (list ?\( ?\[ ?# ?' ?\"))
          (let ((pt (point)))
            (when (elisp-autofmt-native--forward-sexp-with-limit eol)
              (cons pt (point)))))))))

;; ---------------------------------------------------------------------------
;; Internal Cell as List Store Function

(defsubst elisp-autofmt-native--cons-push-item (newelt cons-place)
  "Push NEWELT into CONS-PLACE."
  (setcar cons-place (cons newelt (car cons-place))))

(defsubst elisp-autofmt-native--cons-wrap (ls)
  "Wrap LS into a cons cell."
  (cons ls nil))

(defsubst elisp-autofmt-native--cons-unwrap (cons-place)
  "Unwrap CONS-PLACE into a list."
  (car cons-place))

;; ---------------------------------------------------------------------------
;; Internal Functions

(defun elisp-autofmt-native--indent-region (beg end &optional column)
  "Run `indent-region' from BEG, END and COLUMN.
This runs without a progress reporter."
  ;; Fake the mini-buffer being enabled, so as not to run the progress reporter.
  (elisp-autofmt-native--with-advice 'minibufferp :override
                                     (lambda (&rest _args) t)
    (indent-region beg end column)))

(defun elisp-autofmt-native--indent-region-expanded (beg end &optional column)
  "Run `indent-region' from BEG, END and COLUMN.
This runs without a progress reporter."
  ;; WARNING: for some reason expanding the end is needed for correct results.
  (save-excursion
    (goto-char beg)
    (beginning-of-line)
    (let ((sexp-beg (elisp-autofmt-native--syntax-prev-bracket (point))))
      (when sexp-beg
        (let ((sexp-end (elisp-autofmt-native--syntax-find-end-from-beg sexp-beg)))
          (when sexp-end
            (when (< end sexp-end)
              (setq end sexp-end)))))))

  ;; Fake the mini-buffer being enabled, so as not to run the progress reporter.
  (elisp-autofmt-native--with-advice 'minibufferp :override
                                     (lambda (&rest _args) t)
    (indent-region beg end column)))

(defun elisp-autofmt-native--forward-until-long-line ()
  "Move the point to the beginning of the next line exceeding `fill-column'."
  (let ((result nil))
    (beginning-of-line)
    (while (and (null result) (not (eobp)))
      (let ((eol (line-end-position)))
        (let ((len (- eol (point))))
          (cond
           ((or (< len fill-column)
                ;; If this is a comment o ta string, there is no formatting to be done.
                (elisp-autofmt-native--is-comment-or-string (point)))
            (goto-char (1+ eol)))
           (t
            (setq result len))))))
    result))


(defun elisp-autofmt-native--indent-at-point (pt)
  "A version of `syntax-ppss' to match curly braces.
PT is typically the `(point)'."
  (save-excursion
    (goto-char pt)
    (let ((beg (line-beginning-position)))
      (goto-char beg)
      (skip-chars-forward "[:blank:]")
      (- (point) beg))))

(defun elisp-autofmt-native--wrap-long-line-at-point-by-parent ()
  "Wrap arguments onto the next line in parent S-expressions to reduce right shift."
  (let ((beg (elisp-autofmt-native--syntax-prev-bracket (point)))
        (pt-prev (point))
        (changed nil))
    (when beg
      (let ((ident-curr (elisp-autofmt-native--indent-at-point pt-prev)))
        (unless (zerop ident-curr)
          (let ((block-to-de-indent nil))
            ;; Man loop, looking for the outer brackets.
            (while beg
              (let ((ident-next (elisp-autofmt-native--indent-at-point beg)))
                (cond
                 ((zerop ident-curr)
                  (setq beg nil))
                 (t
                  ;; Check if we should wrap.
                  ;; Convert this:
                  ;;
                  ;;    (long-function-name a b c
                  ;;                        (right-shifted)
                  ;;                        (lines)
                  ;; To this:
                  ;;    (long-function-name
                  ;;      a b c
                  ;;      (right-shifted)
                  ;;      (lines)
                  ;;
                  ;; A little arbitrary, but only consider wrapping
                  ;; arguments for 3 or more indentation levels.
                  ;;
                  (when (< 2 (- ident-curr ident-next))
                    (let ((end (elisp-autofmt-native--syntax-find-end-from-beg beg)))
                      (save-excursion
                        (goto-char (1+ beg))
                        (let ((eol (line-end-position)))
                          (forward-sexp)
                          ;; This line may have been wrapped before.
                          ;; Only add new-line if there is an argument
                          ;; on the same line after the first item
                          ;; (typically a function call).
                          (when (< (point) eol)
                            (setq block-to-de-indent (cons (point) (cons beg end))))))))
                  (setq pt-prev beg)
                  (setq ident-curr ident-next)
                  (setq beg (elisp-autofmt-native--syntax-prev-bracket beg))))))

            (when block-to-de-indent
              (pcase-let ((`(,pt . (,beg . ,end)) block-to-de-indent))
                (goto-char pt)
                (insert "\n")
                (elisp-autofmt-native--indent-region
                 (save-excursion
                   (goto-char beg)
                   (line-beginning-position))
                 end)
                (setq changed t)))))))
    changed))

(defun elisp-autofmt-native--line-break-sexp-with-limit (maybe-join limit)
  "Split up sibling expressions after point until LIMIT.
MAYBE-JOIN collects lines that may be joined."
  (let ((ofs 0)
        (pt-prev-sym-beg (point))
        (pt-next (elisp-autofmt-native--next-sexp-with-limit-position limit)))
    (while (< pt-next limit)
      (goto-char pt-next)
      (setq pt-next (elisp-autofmt-native--next-sexp-with-limit-position limit))
      (when (eq ?\s (char-after (point)))
        (insert "\n")
        (setq pt-next (1+ pt-next))
        (cond
         ((eq ?: (char-after pt-prev-sym-beg))
          (elisp-autofmt-native--cons-push-item (set-marker (make-marker) (point)) maybe-join))))
      (setq pt-prev-sym-beg (1+ (point)))
      (setq ofs (1+ ofs)))
    ofs))

(defun elisp-autofmt-native--wrap-line-at-point-impl (bol-override bol eol maybe-join)
  "Find any S-expression on this line with multiple arguments and split it.
Optionally use BOL-OVERRIDE to override BOL (beginning-of-line).
EOL use the (line-end-position) which is maintained even when lines are split.
MAYBE-JOIN collects lines that may be joined."
  (save-excursion
    ;; FIXME: this line may be a comment or a string.
    (let ((changed nil)
          (s-expr-is-on-line nil))
      (goto-char
       (or bol-override bol))
      (when (elisp-autofmt-native--search-forward-open-sexp-only-code eol)
        (unless (elisp-autofmt-native--is-comment-or-string (point))
          (let ((beg (point))
                (end (elisp-autofmt-native--syntax-find-end-from-beg (1- (point)))))
            (setq bol-override beg)
            (when end
              (setq s-expr-is-on-line t)

              ;; Trim the EOL by the end.
              ;; FIXME: there may be a comment at the end of the line.
              (setq eol (min eol (1- end)))

              (let ((ofs (elisp-autofmt-native--line-break-sexp-with-limit maybe-join eol)))
                (unless (zerop ofs)
                  (setq changed t)
                  (setq eol (+ ofs eol))
                  (setq end (+ ofs end))))

              (when changed
                (elisp-autofmt-native--indent-region-expanded bol end)
                (when nil
                  (condition-case-unless-debug err
                      (elisp-autofmt-native--indent-region bol end)
                    (error (message "Unexpected indent-failure!"))))))))

        (when (and s-expr-is-on-line (null changed)
                   (< bol-override eol))
          (setq
           changed
           (elisp-autofmt-native--wrap-line-at-point-impl bol-override bol eol maybe-join)))

        changed))))

(defun elisp-autofmt-native--wrap-long-line-at-point-by-split (maybe-join)
  "Wraps line, adding lines that may be joined back to MAYBE-JOIN."

  (when elisp-autofmt-native--paranoid-sanity-checks
    (unless (eq (line-beginning-position) (point))
      (error "Point was not at the beginning of the line")))

  (let ((bol (point))
        (eol (line-end-position))
        (changed nil))
    ;; First attempt to split top-level expressions,
    ;; if there are multiple expressions on this line.
    (let ((ofs (elisp-autofmt-native--line-break-sexp-with-limit maybe-join eol)))
      (cond
       ((zerop ofs)
        ;; If the S-expression was not on this line,
        ;; simply split all items in this S-expression.
        (setq changed (elisp-autofmt-native--wrap-line-at-point-impl nil bol eol maybe-join)))
       (t
        (setq changed t)
        (setq eol (+ eol ofs))
        ;; TODO: investigate why this is needed.
        (unless (elisp-autofmt-native--wrap-line-at-point-impl nil bol eol maybe-join)
          ;; Only indent if the prior function did nothing (as it would have indented).
          (elisp-autofmt-native--indent-region bol eol)))))

    changed))

(defun elisp-autofmt-native--extract-join-markers ()
  "Extract TAB characters as markers for soft indent (re-wrap as needed)."
  (goto-char (point-max))
  (let ((result (list)))
    (let ((positions (list)))
      (while (search-backward "\t" nil t)
        (let ((pt (match-beginning 0)))
          (unless (elisp-autofmt-native--is-comment-or-string pt)
            (push pt positions))))
      ;; Build list in a separate pass since character deletion
      ;; causes additional work updating the syntax table.
      (when positions
        (let ((ofs 0))
          (while positions
            (let ((pt (pop positions)))
              (let ((pt-ofs (- pt ofs)))
                (push (set-marker (make-marker) pt-ofs) result)
                (delete-region pt-ofs (1+ pt-ofs))
                (setq ofs (1+ ofs))))))))
    result))

(defun elisp-autofmt-native--fits-in-block-bounds
    (block-bounds current-indent fill-column-clamped)
  "Return non-nil when BLOCK-BOUNDS does not exceed FILL-COLUMN-CLAMPED.
The CURRENT-INDENT is subtracted."
  (save-excursion
    (goto-char (car block-bounds))
    (when elisp-autofmt-native--paranoid-sanity-checks
      (unless (eq (point) (line-beginning-position))
        (error "Was not at line beginning!")))

    (let ((fits t))
      (while (and fits
                  (< (point) (cdr block-bounds)))
        (let* ((eol (line-end-position))
               (len (- eol (point))))

          ;; Ensure (bol + indent) is white space.
          ;; (when elisp-autofmt-native--paranoid-sanity-checks)

          (cond
           ((<= fill-column-clamped (- len current-indent))
            (setq fits nil))
           (t ;; Next line.
            (goto-char (1+ eol))))))
      fits)))

(defun elisp-autofmt-native--would-wrapping-fit (beg end eol block-bounds)
  "Return non-nil if the line from BEG can be wrapped.
END represents the first non white-space character.
EOL represents the line-ending for BEG.
Optionally BLOCK-BOUNDS can be passed in which defines a multi-line block."
  (let ((line-content-length (- eol end))
        (fits nil))
    (let ((prev-eol (1- beg)))
      (goto-char prev-eol)
      (let ((prev-bol (line-beginning-position)))
        ;; Add one because there will be a space between this and the joining line.
        (let ((prev-line-width (1+ (- prev-eol prev-bol))))
          ;; It's not impossible the line is too long,
          ;; in this case always fail fail early.
          (when (< prev-line-width fill-column)
            (when (< (+ prev-line-width line-content-length) fill-column)
              (setq fits (cond
                          (block-bounds
                           (let ((current-indent (- end beg))
                                 (fill-column-clamped (- fill-column prev-line-width))
                                 ;; Start on the next line, this has already been accounted for.
                                 (range (cons (1+ eol) (cdr block-bounds))))

                             (elisp-autofmt-native--fits-in-block-bounds
                              range
                              current-indent
                              fill-column-clamped)))
                          ;; No additional multi-line checks needed.
                          (t
                           t))))))))
    fits))

(defun elisp-autofmt-native--format-current-buffer ()
  "Indent and wrap lines for the current buffer."
  (let ((maybe-join
         (elisp-autofmt-native--cons-wrap (elisp-autofmt-native--extract-join-markers))))
    (let ((this-line-length 0))

      (elisp-autofmt-native--indent-region (point-min) (point-max) nil)

      (let ((last-state (cons 0 0)))
        (goto-char (point-min))
        (while (setq this-line-length (elisp-autofmt-native--forward-until-long-line))
          (when elisp-autofmt-native--verbose-info
            (elisp-autofmt-native--printf
             "%s\n^ long line of %d > %d chars found (trying to split)!\n"
             (buffer-substring-no-properties (line-beginning-position) (line-end-position))
             this-line-length
             fill-column))
          (cond
           ((and (eq (car last-state) (point)) (eq (cdr last-state) this-line-length))
            ;; Indenting didn't change the line length, continue.
            (forward-line 1))
           (t
            (setcar last-state (point))
            (setcdr last-state this-line-length)
            (unless (save-excursion
                      (elisp-autofmt-native--wrap-long-line-at-point-by-split maybe-join))
              ;; Could do nothing, move to the next line.
              (forward-line 1))))))

      (let ((last-state (cons 0 0)))
        (goto-char (point-min))
        (while (setq this-line-length (elisp-autofmt-native--forward-until-long-line))
          (when elisp-autofmt-native--verbose-info
            (elisp-autofmt-native--printf
             "%s\n^ long line of %d > %d chars found (trying to wrap parent)!\n"
             (buffer-substring-no-properties (line-beginning-position) (line-end-position))
             this-line-length
             fill-column))

          (cond
           ((and (eq (car last-state) (point)) (eq (cdr last-state) this-line-length))
            (forward-line 1))
           (t
            (setcar last-state (point))
            (setcdr last-state this-line-length)
            (unless (save-excursion
                      (elisp-autofmt-native--wrap-long-line-at-point-by-parent))
              ;; Could do nothing, move to the next line.
              (forward-line 1)))))))

    (setq maybe-join (sort
                      (elisp-autofmt-native--cons-unwrap maybe-join)
                      (lambda (a b)
                        ;; TODO: confirm order is OK.
                        (< (marker-position a) (marker-position b)))))

    (while maybe-join
      ;; This will always be at the line beginning.
      ;; Note that these markers are "NEVER" added after comments,
      ;; so there is no risk of joining back into a comment.
      (let* ((beg
              (progn
                (goto-char (marker-position (pop maybe-join)))
                (line-beginning-position)))
             (eol (line-end-position))
             (end
              (progn
                (skip-chars-forward "[:blank:]" eol)
                (point))))

        ;; Check the line wrapped does NOT contain an S-expression that is it's self multi-line.
        (unless (save-excursion
                  (goto-char end)
                  (let ((is-multi-line nil))
                    ;; Check the previous line is not the tail of a multi-line block.
                    (unless is-multi-line
                      (goto-char beg)
                      (forward-line -1)
                      (let ((sexp-beg (elisp-autofmt-native--syntax-prev-bracket (point))))
                        (when sexp-beg
                          ;; The beginning starts before the line beginning.
                          (when (< sexp-beg (point))
                            (let ((sexp-end
                                   (elisp-autofmt-native--syntax-find-end-from-beg sexp-beg)))
                              (when sexp-end
                                (when (<= sexp-end (line-end-position))
                                  (setq is-multi-line t))))))))
                    is-multi-line))

          ;; Check that if the line being indented is part of a multi-line block.
          ;; In that case, it's more involved to check that the entire block has enough room.
          (let ((block-bounds nil)
                (prev-eol (1- beg)))
            (save-excursion
              ;; When wrapping an argument, we may need to account for  multi-line blocks
              ;; that involve the outer S-expression, e.g:
              ;;
              ;;    (some-function
              ;;      foo
              ;;      a
              ;;      b
              ;;      long-name-which-may-exceed-limit
              ;;      c)
              ;;
              ;; Causing the following arguments to wrap as well:
              ;;
              ;;    (some-function foo
              ;;                   a
              ;;                   b
              ;;                   long-name-which-may-exceed-limit
              ;;                   c)
              ;;
              ;; In this case, the line-length of lines after after the first,
              ;; until the end of the outer scope should be taken into account.
              ;;
              ;; Detect this case by checking if the outer S-expression
              ;; (before this line starts) begins equal or after the previous lines beginning.
              ;; In that case we know the previous expression is not a sibling element
              ;; where indentation won't flow onto following expressions.
              ;;
              ;; TODO: macros may (declare (indent 3)) which would cause the following
              ;; expressions NOT to be indented in some cases, this is not yet supported.

              (goto-char prev-eol)
              (let ((prev-bol (line-beginning-position)))
                (let ((sexp-outer-beg (elisp-autofmt-native--syntax-prev-bracket beg)))
                  (when (<= prev-bol sexp-outer-beg)
                    (let ((sexp-outer-end
                           (elisp-autofmt-native--syntax-find-end-from-beg sexp-outer-beg)))
                      (when sexp-outer-end
                        ;; The outer expression bounds ends after this line.
                        (when (< eol sexp-outer-end)
                          (setq block-bounds (cons sexp-outer-beg sexp-outer-end))
                          ;; Clamp by the functions indent (if it can be found).
                          (let* ((fn-sym-range
                                  (elisp-autofmt-native--fn-id-from-sexp-beg sexp-outer-beg))
                                 (fn-sym-as-str
                                  (buffer-substring-no-properties
                                   (car fn-sym-range)
                                   (cdr fn-sym-range))))
                            (when fn-sym-as-str
                              (let ((fn-sym (intern fn-sym-as-str)))
                                (let ((fn-indent (function-get fn-sym 'lisp-indent-function)))
                                  (when fn-indent
                                    (when (symbolp fn-indent)
                                      (setq
                                       fn-indent
                                       (function-get fn-indent 'lisp-indent-function)))
                                    (when (and fn-indent (numberp fn-indent))
                                      (cond
                                       ;; When zero there is no use in considering the bounds
                                       ((zerop fn-indent)
                                        (setq block-bounds nil))
                                       ;; Above zero, step over `fn-indent' S-expressions to
                                       ;; find which need to be checked for indentation.
                                       (t
                                        (goto-char (cdr fn-sym-range))
                                        (let ((i fn-indent))
                                          (while (and
                                                  (< 0 i)
                                                  (elisp-autofmt-native--forward-sexp-with-limit
                                                   sexp-outer-end))
                                            (setq i (1- i)))

                                          ;; Limit the check to `fn-indent' arguments.
                                          (when (zerop i)
                                            (setcdr block-bounds (point))))))))))))))))))

              ;; If the outer scope is not a concern, the scope beginning on this line may need
              ;; to be accounted for too.
              ;;
              ;; The multi-line block may be structured like this:
              ;;
              ;;    (some-function
              ;;      (foo a
              ;;           b
              ;;           long-name-which-may-exceed-limit
              ;;           c)
              ;;
              ;; Which would become:
              ;;
              ;;    (some-function (foo a
              ;;                        b
              ;;                        long-name-which-may-exceed-limit
              ;;                        c)
              ;;
              (unless block-bounds
                (goto-char beg)
                ;; Needed for the search to work.
                (when (elisp-autofmt-native--search-forward-open-sexp-only-code eol)
                  (let ((sexp-end (elisp-autofmt-native--syntax-find-end-from-beg (1- (point)))))
                    (when sexp-end
                      (when (<= eol sexp-end)
                        (setq block-bounds (cons (1- (point)) sexp-end)))))))

              (when (elisp-autofmt-native--would-wrapping-fit beg end eol block-bounds)

                (when elisp-autofmt-native--paranoid-sanity-checks
                  (let ((str (buffer-substring-no-properties prev-eol end)))
                    (unless (string-empty-p (string-trim-right str))
                      (elisp-autofmt-native--printf "\n%s\n" str)
                      (error "Attempted to join lines but removed non-white-space characters!"))))
                (delete-region prev-eol end)
                (goto-char prev-eol)
                (insert " ")

                (when block-bounds
                  (let ((ofs (- end prev-eol)))
                    (elisp-autofmt-native--indent-region-expanded
                     (point) ;; Could also indent at next line.
                     (1+ (- (cdr block-bounds) ofs)))))))))))))


;; ---------------------------------------------------------------------------
;; Main Function

;;;###autoload
(defun elisp-autofmt-native (buf)
  "Format BUF using settings from the current buffer."
  (let ((orig-fill-column fill-column)
        (orig-lisp-indent-function lisp-indent-function)
        (orig-lisp-indent-offset lisp-indent-offset))
    (with-current-buffer buf
      ;; TODO: turn undo on later?
      (setq-local buffer-undo-list t)
      (setq-local pending-undo-list nil)
      (emacs-lisp-mode)

      (setq-local indent-tabs-mode nil)
      (setq-local fill-column orig-fill-column)
      (setq-local lisp-indent-function orig-lisp-indent-function)
      (setq-local lisp-indent-offset orig-lisp-indent-offset)

      (elisp-autofmt-native--format-current-buffer))))

(provide 'elisp-autofmt-native)
;;; elisp-autofmt-native.el ends here

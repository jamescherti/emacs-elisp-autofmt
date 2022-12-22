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
(defconst elisp-autofmt-native--paranoid-sanity-checks t)

(when elisp-autofmt-native--paranoid-sanity-checks
  (defun printf (&rest args)
    "Debug printing using ARGS."
    (princ (apply #'format args)
           #'external-debugging-output)))

;; ---------------------------------------------------------------------------
;; Internal Generic Utilities

(defmacro elisp-autofmt-native--with-advice (fn-orig where fn-advice &rest body)
  "Execute BODY with advice added WHERE using FN-ADVICE is added to FN-ORIG."
  (declare
   (indent 3))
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
    (while (and (null result)
                (not (eobp)))
      (let ((eol (line-end-position)))
        (let ((len (- eol (point))))
          (cond
           ((< len fill-column)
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
        (pt-init (point))
        (pt-prev-sym-beg (point))
        (is-first t)
        (pt-next (elisp-autofmt-native--next-sexp-with-limit-position limit)))
    (while (< pt-next limit)
      (goto-char pt-next)
      (setq pt-next (elisp-autofmt-native--next-sexp-with-limit-position limit))
      (when (eq ?\s (char-after (point)))
        (insert "\n")
        (setq pt-next (1+ pt-next))
        (cond
         ((eq ?: (char-after pt-prev-sym-beg))
          (elisp-autofmt-native--cons-push-item (set-marker (make-marker) (point)) maybe-join))
         (is-first
          ;; Only consider re-wrapping if this is the first S-expression on this line.
          ;; Otherwise this tends towards:
          ;; (foo (bar) (baz 1 2 3 ) (some wrapped
          ;;                               command))
          ;; ;;                       ^ too much right shift!
          (let ((sexp-beg-outer (elisp-autofmt-native--syntax-prev-bracket pt-init)))
            (when (< sexp-beg-outer (line-beginning-position))
              ;; If this is the beginning of a multi-line S-expression.
              ;; Make it a candidate for merging back.
              ;; Why is this important... consider this case:
              ;;
              ;; This:
              ;;    (let ((foo (function-name (with arguments))))
              ;;
              ;; Will first wrap the outer most, then the inner most.
              ;;
              ;;    (let
              ;;       ((foo (function-name
              ;;               (with arguments))))
              ;;
              ;; Where the new line looks strange, so - add the point after the multi-line
              ;; S-expression as a candidate to wrap back,
              ;; if the values within it end up being wrapped too.
              ;;
              ;; Note that we could check the the character after (1+ (point))
              ;; is an opening bracket, don't do this because it skips quoted S-expressions.
              (let ((sexp-beg
                     (save-excursion
                       (elisp-autofmt-native--search-forward-open-sexp pt-next))))
                (when sexp-beg
                  (elisp-autofmt-native--cons-push-item
                   (set-marker (make-marker) (point))
                   maybe-join))))))))
      (setq is-first nil)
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
              (setq eol
                    (min eol (1- end)))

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

        (when (and s-expr-is-on-line
                   (null changed)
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

(defun
    elisp-autofmt-native--fits-in-multi-line-bounds
    (multi-line-block-bounds current-indent fill-column-clamped)
  "XX."
  (save-excursion
    (goto-char (car multi-line-block-bounds))
    (when elisp-autofmt-native--paranoid-sanity-checks
      (unless (eq (point) (line-beginning-position))
        (error "Was not at line beginning!")))

    (let ((fits t))
      (while (and fits
                  (< (point) (cdr multi-line-block-bounds)))
        (let* ((eol (line-end-position))
               (len (- eol (point))))

          (when elisp-autofmt-native--paranoid-sanity-checks
            ;; Ensure (bol + indent) is white space.
            )

          (cond
           ((< fill-column-clamped (- len current-indent))
            (setq fits nil))
           (t ;; Next line.
            (goto-char (1+ eol))))))
      fits)))

(defun elisp-autofmt-native--would-wrapping-fit (beg end eol multi-line-block-bounds)
  "Return non-nil if the line from BEG can be wrapped.
END represents the first non white-space character.
EOL represents the line-ending for BEG."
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
              (setq fits
                    (cond
                     (multi-line-block-bounds
                      (let ((current-indent (- end beg))
                            (fill-column-clamped (- fill-column prev-line-width))
                            ;; Start on the next line, this has already been accounted for.
                            (range (cons (1+ eol) (cdr multi-line-block-bounds))))

                        (elisp-autofmt-native--fits-in-multi-line-bounds
                         range
                         current-indent
                         fill-column-clamped)))
                     ;; No additional multi-line checks needed.
                     (t
                      t))))))))
    fits))

(defun elisp-autofmt-native--format-current-buffer ()
  "Indent and wrap lines for the current buffer."
  (let
      ((maybe-join
        (elisp-autofmt-native--cons-wrap (elisp-autofmt-native--extract-join-markers))))
    (let ((this-line-length 0))

      (elisp-autofmt-native--indent-region (point-min) (point-max) nil)

      (let ((last-state (cons 0 0)))
        (goto-char (point-min))
        (while (setq this-line-length (elisp-autofmt-native--forward-until-long-line))
          (cond
           ((and (eq (car last-state) (point))
                 (eq (cdr last-state) this-line-length))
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
          (cond
           ((and (eq (car last-state) (point))
                 (eq (cdr last-state) this-line-length))
            (forward-line 1))
           (t
            (setcar last-state (point))
            (setcdr last-state this-line-length)
            (unless (save-excursion
                      (elisp-autofmt-native--wrap-long-line-at-point-by-parent))
              ;; Could do nothing, move to the next line.
              (forward-line 1)))))))

    (setq maybe-join
          (sort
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
                            (let
                                ((sexp-end
                                  (elisp-autofmt-native--syntax-find-end-from-beg sexp-beg)))
                              (when sexp-end
                                (when (<= sexp-end (line-end-position))
                                  (setq is-multi-line t))))))))
                    is-multi-line))

          (let ((multi-line-block-bounds nil))
            (save-excursion
              (goto-char end)
              ;; Needed for the search to work.
              (when (elisp-autofmt-native--search-forward-open-sexp-only-code eol)
                (let ((sexp-end (elisp-autofmt-native--syntax-find-end-from-beg (1- (point)))))
                  (when sexp-end
                    (when (<= eol sexp-end)
                      (setq multi-line-block-bounds (cons (1- (point)) sexp-end)))))))

            (when (elisp-autofmt-native--would-wrapping-fit beg end eol multi-line-block-bounds)
              (let ((prev-eol (1- beg)))
                (when elisp-autofmt-native--paranoid-sanity-checks
                  (let ((str (buffer-substring-no-properties prev-eol end)))
                    (unless (string-empty-p (string-trim-right str))
                      (elisp-autofmt-native--printf "\n%s\n" str)
                      (error "Attempted to join lines but removed non-white-space characters!"))))
                (delete-region prev-eol end)
                (goto-char prev-eol)
                (insert " ")

                (when multi-line-block-bounds
                  (let ((ofs (- end prev-eol)))
                    (elisp-autofmt-native--indent-region
                     (line-beginning-position) ;; Could also indent at next line.
                     (1+ (- (cdr multi-line-block-bounds) ofs)))))))))))))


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

;;; elisp-autofmt-with-emacs.el --- ELisp auto-format (native) -*- lexical-binding: t -*-

;; SPDX-License-Identifier: GPL-3.0-or-later
;; Copyright (C) 2022  Campbell Barton

;; Author: Campbell Barton <ideasman42@gmail.com>

;; URL: https://codeberg.org/ideasman42/emacs-elisp-autofmt
;; Version: 0.1
;; Package-Requires: ((emacs "28.1"))

;;; Code:

(defun printf (&rest args)
  (princ (apply #'format args)
         #'external-debugging-output))


(defmacro with-timer (title &rest forms)
  "Run the given FORMS, counting the elapsed time.
A message including the given TITLE and the corresponding elapsed
time is displayed."
  (declare
   (indent 1))
  (let ((nowvar (make-symbol "now"))
        (body
         `(progn
            ,@forms)))
    `(let ((,nowvar (current-time)))
       (printf "%s..." ,title)
       (prog1
           ,body
         (let ((elapsed (float-time (time-subtract (current-time) ,nowvar))))
           (printf "%s... done (%.3fs)\n" ,title elapsed))))))


;; ---------------------------------------------------------------------------
;; Internal Syntax Table Utilities

(defun elisp-autofmt-with-emacs--forward-sexp-with-limit (limit)
  "Move forward one sibling S-expression, within limit."
  (let ((pos-init (point)))
    (condition-case err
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

(defun elisp-autofmt-with-emacs--backward-sexp-with-limit (limit)
  "Move backward one sibling S-expression, within limit."
  (let ((pos-init (point)))
    (condition-case err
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

(defun elisp-autofmt-with-emacs--is-comment-or-string (pt)
  "Is string or comment."
  (let ((state (syntax-ppss pt)))
    (or (nth 3 state) (nth 4 state))))

(defun elisp-autofmt-with-emacs--syntax-prev-bracket (pt)
  "A version of `syntax-ppss' to match curly braces.
PT is typically the `(point)'."
  (let ((beg
         (ignore-errors
           (elt (syntax-ppss pt) 1))))
    beg))

(defun elisp-autofmt-with-emacs--syntax-find-end-from-beg (beg)
  ;; Note that `end' may be nil for un-matched brackets.
  ;; The caller must handle this case.
  (let ((end
         (ignore-errors
           (scan-sexps beg 1))))
    end))

(defsubst elisp-autofmt-with-emacs--search-forward-open-sexp (end)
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

(defun elisp-autofmt-with-emacs--search-forward-open-sexp-only-code (end)
  "Search forward syntax table for an opening bracket until END.
This has the same behavior as `search-forward'."
  (skip-syntax-forward "^(" (1- end))
  (cond
   ;; 4 is the code for opening brackets, see:
   ;; https://www.gnu.org/software/emacs/manual/html_node/elisp/Syntax-Table-Internals.html
   ((eq 4 (car (syntax-after (point))))
    (forward-char 1)
    (or (null (elisp-autofmt-with-emacs--is-comment-or-string (point)))
        ;; Search again.
        (elisp-autofmt-with-emacs--search-forward-open-sexp-only-code end)))
   (t
    nil)))

;; ---------------------------------------------------------------------------
;; Internal Functions

(defmacro elisp-autofmt-with-emacs--with-advice (fn-orig where fn-advice &rest body)
  "Execute BODY with advice added WHERE using FN-ADVICE temporarily added to FN-ORIG."
  (declare
   (indent 1))
  `(let ((fn-advice-var ,fn-advice))
     (unwind-protect (progn
                       (advice-add ,fn-orig ,where fn-advice-var)
                       ,@body)
       (advice-remove ,fn-orig fn-advice-var))))

(defun elisp-autofmt-with-emacs--indent-region (beg end &optional column)
  "Run `indent-region' from BEG, END and COLUMN.
This runs without a progress reporter."
  ;; Fake the mini-buffer being enabled, so as not to run the progress reporter.
  (elisp-autofmt-with-emacs--with-advice 'minibufferp :override (lambda (&rest args) t)
                                         (indent-region beg end column)))

(defun elisp-autofmt-with-emacs--indent-region-expanded (beg end &optional column)
  "Run `indent-region' from BEG, END and COLUMN.
This runs without a progress reporter."
  ;; WARNING: for some reason expanding the end is needed for correct results.
  (save-excursion
    (goto-char beg)
    (beginning-of-line)
    (let ((sexpr-beg (elisp-autofmt-with-emacs--syntax-prev-bracket (point))))
      (when sexpr-beg
        (let ((sexpr-end (elisp-autofmt-with-emacs--syntax-find-end-from-beg sexpr-beg)))
          (when sexpr-end
            (when (< end sexpr-end)
              (setq end sexpr-end)))))))

  ;; Fake the mini-buffer being enabled, so as not to run the progress reporter.
  (elisp-autofmt-with-emacs--with-advice 'minibufferp :override (lambda (&rest args) t)
                                         (indent-region beg end column)))

(defun elisp-autofmt-with-emacs--next-long-line ()
  "Moves the point to the beginning of the next line exceeding `fill-column'."
  (let ((result nil)
        (pos-init (point)))
    (beginning-of-line)
    (forward-line 1)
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


(defun elisp-autofmt-with-emacs--indent-at-point (pt)
  "A version of `syntax-ppss' to match curly braces.
PT is typically the `(point)'."

  (save-excursion
    (goto-char pt)
    (let ((beg (line-beginning-position)))
      (goto-char beg)
      (skip-chars-forward "[:blank:]")
      (- (point) beg))))

(defun elisp-autofmt-with-emacs--wrap-long-line-at-point-by-parent ()
  (let ((beg (elisp-autofmt-with-emacs--syntax-prev-bracket (point)))
        (pt-prev (point))
        (changed nil))
    (when beg
      (let ((ident-curr (elisp-autofmt-with-emacs--indent-at-point pt-prev)))
        (unless (zerop ident-curr)
          (let ((block-to-de-indent nil))
            ;; Man loop, looking for the outer brackets.
            (while beg
              (let ((ident-next (elisp-autofmt-with-emacs--indent-at-point beg)))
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
                    (let ((end (elisp-autofmt-with-emacs--syntax-find-end-from-beg beg)))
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
                  (setq beg (elisp-autofmt-with-emacs--syntax-prev-bracket beg))))))

            (when block-to-de-indent
              (pcase-let ((`(,pt . (,beg . ,end)) block-to-de-indent))
                (goto-char pt)
                (insert "\n")
                (elisp-autofmt-with-emacs--indent-region
                 (save-excursion
                   (goto-char beg)
                   (line-beginning-position))
                 end)
                (setq changed t)))))))
    changed))

(defun elisp-autofmt-with-emacs--line-break-sexp-with-limit (line-join-candidate-extra limit)
  "Split up sibling expressions after point until LIMIT."
  (let ((ofs 0))

    (let ((pos-prev (point))
          (is-kw-prev (eq ?: (char-after (point))))
          (is-kw nil)
          (newline-prev nil))

      ;; The moons are aligned, we can break the line into small parts.
      (while (and (< (point) limit)
                  (elisp-autofmt-with-emacs--forward-sexp-with-limit limit))
        (when (< (point) limit)

          (save-excursion
            (goto-char pos-prev)
            (skip-chars-forward "[:blank:]")

            (setq is-kw (eq ?: (char-after (point)))))

          ;; Only break if this is not the last argument.
          ;; (error "%s" (char-to-string (char-after (point))))
          (setq newline-prev nil)
          (when (eq ?\s (char-after (point)))
            (insert "\n")
            (setq newline-prev t)

            (when is-kw-prev
              (setcdr
               line-join-candidate-extra
               (cons (set-marker (make-marker) pos-prev) (cdr line-join-candidate-extra)))))
          (setq ofs (1+ ofs)))
        (setq pos-prev (point))
        (setq is-kw-prev is-kw))

      (when (and is-kw-prev
                 newline-prev)
        (setcdr
         line-join-candidate-extra
         (cons (set-marker (make-marker) pos-prev) (cdr line-join-candidate-extra)))))

    ofs))

(defun elisp-autofmt-with-emacs--line-break-sexp-with-limit-kw-pair (limit)
  "Split up sibling expressions after point until LIMIT with keyword pairing."
  (let ((ofs 0)
        (beg-limit (point)))
    (let ((beg (elisp-autofmt-with-emacs--syntax-prev-bracket (point))))
      (when beg
        (let ((end (elisp-autofmt-with-emacs--syntax-find-end-from-beg beg)))
          (when end
            ;; Clamp the limit.
            (setq limit
                  (min end limit))
            (goto-char limit)
            (when (elisp-autofmt-with-emacs--backward-sexp-with-limit beg-limit)
              (let ((pt-prev (point))
                    (is-kw-prev nil)
                    (non-kw-count 0))
                (while (< beg-limit (point))
                  (let ((is-kw (eq ?: (char-after (point)))))
                    (cond
                     (is-kw
                      (when (and (null is-kw-prev)
                                 (not (memq (char-before (point)) (list ?\( ?\[))))
                        (insert "\n")
                        (setq ofs (1+ ofs))
                        (goto-char (1- (point)))))
                     ((< 0 non-kw-count)
                      ;; Account for multiple non-keyword arguments after a keyword.
                      (save-excursion
                        (goto-char pt-prev)
                        (setq ofs (1+ ofs)))))

                    (cond
                     (is-kw
                      (setq non-kw-count 0))
                     (t
                      (setq non-kw-count (1+ non-kw-count))))

                    (unless (elisp-autofmt-with-emacs--backward-sexp-with-limit beg-limit)
                      (goto-char beg-limit))
                    (setq pt-prev (point))
                    (setq is-kw-prev is-kw))))
              (goto-char limit))))))

    ofs))

(defun
    elisp-autofmt-with-emacs--line-break-sexp-with-limit-and-kw-pair-support
    (line-join-candidate-extra limit do-kw-pairs)
  "Break arguments in the current S-expression until LIMIT.
When DO-KW-PAIRS is non-nil, pair up keywords and their values."
  (cond
   (do-kw-pairs
    (elisp-autofmt-with-emacs--line-break-sexp-with-limit-kw-pair limit))
   (t
    (elisp-autofmt-with-emacs--line-break-sexp-with-limit line-join-candidate-extra limit))))

(defun
    elisp-autofmt-with-emacs--wrap-long-line-at-point-by-splitting-impl
    (line-join-candidate-extra bol-override bol eol do-kw-pairs)
  "Find any S-expression on this line with multiple arguments and split it.
Optionally use BOL-OVERRIDE to override BOL (beginning-of-line).
EOL use the (line-end-position) which is maintained even when lines are split."
  (save-excursion
    ;; FIXME: this line may be a comment or a string.
    (let ((changed nil)
          (s-expr-is-on-line nil))
      (goto-char
       (or bol-override bol))
      (when (elisp-autofmt-with-emacs--search-forward-open-sexp-only-code eol)
        (unless (elisp-autofmt-with-emacs--is-comment-or-string (point))
          (let ((beg (point))
                (end (elisp-autofmt-with-emacs--syntax-find-end-from-beg (1- (point)))))
            (setq bol-override beg)
            (when end
              (setq s-expr-is-on-line t)

              ;; Trim the EOL by the end.
              ;; FIXME: there may be a comment at the end of the line.
              (setq eol
                    (min eol (1- end)))

              (let
                  ((ofs
                    (elisp-autofmt-with-emacs--line-break-sexp-with-limit-and-kw-pair-support
                     line-join-candidate-extra
                     eol
                     do-kw-pairs)))
                (unless (zerop ofs)
                  (setq changed t)
                  (setq eol (+ ofs eol))
                  (setq end (+ ofs end))))

              (when changed
                (elisp-autofmt-with-emacs--indent-region-expanded bol end)

                (when nil
                  (condition-case-unless-debug err
                      (elisp-autofmt-with-emacs--indent-region bol end)
                    (error (message "Unexpected indent-failure!"))))))))

        (when (and s-expr-is-on-line
                   (null changed)
                   (< bol-override eol))
          (setq
           changed
           (elisp-autofmt-with-emacs--wrap-long-line-at-point-by-splitting-impl
            line-join-candidate-extra
            bol-override
            bol
            eol
            do-kw-pairs)))

        changed))))

(defun
    elisp-autofmt-with-emacs--wrap-long-line-at-point-by-splitting
    (line-join-candidate-extra do-kw-pairs)
  (let ((bol (line-beginning-position))
        (eol (line-end-position))
        (changed nil)
        (ofs 0))

    ;; If the S-expression was not on this line,
    ;; simply split all items in this S-expression.
    (goto-char bol)
    (cond
     (do-kw-pairs
      ;; Wrap pairing up properties.
      (setq ofs (elisp-autofmt-with-emacs--line-break-sexp-with-limit-kw-pair eol))
      (when (zerop ofs)
        (goto-char bol)
        (setq ofs (elisp-autofmt-with-emacs--line-break-sexp-with-limit eol))))

     (t
      ;; Wrap all.
      (setq
       ofs
       (elisp-autofmt-with-emacs--line-break-sexp-with-limit line-join-candidate-extra eol))))

    (unless (zerop ofs)
      (setq eol (+ eol ofs)))

    (cond
     (changed
      (elisp-autofmt-with-emacs--indent-region bol eol))
     (t
      (elisp-autofmt-with-emacs--wrap-long-line-at-point-by-splitting-impl
       line-join-candidate-extra
       nil
       bol
       eol
       do-kw-pairs)))))

(defun elisp-autofmt-with-emacs--extract-tabs-as-markers ()
  "Extract TAB characters as markers for soft indent (re-wrap as needed)."
  (goto-char (point-max))
  (let ((result (list)))
    (let ((positions (list)))
      (while (search-backward "\t" nil t)
        (let ((pt (match-beginning 0)))
          (unless (elisp-autofmt-with-emacs--is-comment-or-string pt)
            (push pt positions))))
      ;; Build list in a separate pass since character deletion
      ;; causes additional work updating the syntax table.
      (when positions
        (let ((ofs 0))
          (while positions
            (let ((pt (pop positions)))
              (let ((pt-x (- pt ofs)))
                (push (set-marker (make-marker) pt-x) result)
                (delete-region pt-x (1+ pt-x))
                (setq ofs (1+ ofs))))))))
    result))

(defun elisp-autofmt-with-emacs--would-wrapping-fit (beg end eol)
  "Return non-nil if the line from BEG can be wrapped.
END represents the first non white-space character.
EOL represents the line-ending for BEG."
  (let ((line-content-length (1+ (- eol end))))
    (let ((prev-eol (1- beg)))
      (goto-char prev-eol)
      (let ((prev-bol (line-beginning-position)))
        (let ((prev-line-width (- prev-eol prev-bol)))
          (< (+ prev-line-width line-content-length) fill-column))))))

(defun elisp-autofmt-with-emacs--format-current-buffer ()
  "Indent and wrap lines for the current buffer."
  (let ((line-join-candidate-markers (elisp-autofmt-with-emacs--extract-tabs-as-markers))
        (line-join-candidate-extra (cons nil nil)))
    (let ((this-line-length 0))

      (elisp-autofmt-with-emacs--indent-region (point-min) (point-max) nil)

      (dolist (do-kw-pairs (list nil))
        (let ((last-state (cons 0 0)))
          (goto-char (point-min))
          (while (setq this-line-length (elisp-autofmt-with-emacs--next-long-line))
            (unless (and (eq (car last-state) (point))
                         (eq (cdr last-state) this-line-length))
              (setcar last-state (point))
              (setcdr last-state this-line-length)
              (when (save-excursion
                      (elisp-autofmt-with-emacs--wrap-long-line-at-point-by-splitting
                       line-join-candidate-extra
                       do-kw-pairs))
                ;; Re-scan the lines in-case multiple wrapping is needed.
                (forward-line -1))))))

      (let ((last-state (cons 0 0)))
        (goto-char (point-min))
        (while (setq this-line-length (elisp-autofmt-with-emacs--next-long-line))
          (unless (and (eq (car last-state) (point))
                       (eq (cdr last-state) this-line-length))
            (setcar last-state (point))
            (setcdr last-state this-line-length)
            (when (save-excursion
                    (elisp-autofmt-with-emacs--wrap-long-line-at-point-by-parent))
              (forward-line -1))))))

    (let ((line-join-candidate-extra-list (cdr line-join-candidate-extra)))
      (when line-join-candidate-extra-list
        (while line-join-candidate-extra-list
          (push (pop line-join-candidate-extra-list) line-join-candidate-markers)))
      (setq line-join-candidate-markers
            (sort
             line-join-candidate-markers
             (lambda (a b)
               ;; TODO: confirm order is OK.
               (< (marker-position a) (marker-position b))))))

    (while line-join-candidate-markers
      ;; This will always be at the line beginning.
      ;; Note that these markers are "NEVER" added after comments,
      ;; so there is no risk of joining back into a comment.
      (let* ((beg
              (progn
                (goto-char (marker-position (pop line-join-candidate-markers)))
                (line-beginning-position)))
             (eol (line-end-position))
             (end
              (progn
                (skip-chars-forward "[:blank:]" eol)
                (point))))

        ;; Check the line wrapped does NOT contain an S-expression that is it's self multi-line.
        (unless (save-excursion
                  (goto-char beg)
                  (let ((is-multi-line nil))
                    ;; Needed for the search to work.
                    (when (elisp-autofmt-with-emacs--search-forward-open-sexp-only-code eol)
                      (let
                          ((sexpr-end
                            (elisp-autofmt-with-emacs--syntax-find-end-from-beg (point))))
                        (when sexpr-end
                          (when (<= eol sexpr-end)
                            (setq is-multi-line t)))))

                    ;; Check the previous line id  not the tail of a multi-line block.
                    (unless is-multi-line
                      (goto-char beg)
                      (forward-line -1)
                      (let ((sexpr-beg (elisp-autofmt-with-emacs--syntax-prev-bracket (point))))
                        (when sexpr-beg
                          ;; The beginning starts before the line beginning.
                          (when (< sexpr-beg (point))
                            (let
                                ((sexpr-end
                                  (elisp-autofmt-with-emacs--syntax-find-end-from-beg sexpr-beg)))
                              (when sexpr-end
                                (when (<= sexpr-end (line-end-position))
                                  (setq is-multi-line t))))))))
                    is-multi-line))

          (when (elisp-autofmt-with-emacs--would-wrapping-fit beg end eol)
            (let ((prev-eol (1- beg)))
              (delete-region prev-eol end)
              (goto-char prev-eol)
              (insert " "))))))))

;; ---------------------------------------------------------------------------
;; Main Function

;;;###autoload
(defun elisp-autofmt-with-emacs (buf)
  "Format BUF using settings from the current buffer."
  (let ((buf-dst (current-buffer))
        (orig-fill-column fill-column))

    ;; (message "%d\n" fill-column)

    (with-current-buffer buf
      ;; TODO: turn undo on later?
      (setq-local buffer-undo-list t)
      (setq-local pending-undo-list nil)
      (emacs-lisp-mode)

      (setq-local indent-tabs-mode nil)
      (setq-local fill-column orig-fill-column)

      (elisp-autofmt-with-emacs--format-current-buffer))))

(provide 'elisp-autofmt-with-emacs)
;;; elisp-autofmt-with-emacs.el ends here

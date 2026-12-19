;; try/catch is a handler that does not resume.

(defun try (thunk on-error)
  (handle thunk (lambda (eff k) (on-error eff))))

;; Errors raised by the machine are performs too.
(print (try (lambda () (+ 1 (car 5)))
            (lambda (e) (list 'caught e))))

;; A handler may also repair the error by resuming with a value.
(print (handle (lambda () (+ 1 (car 5)))
               (lambda (eff k) (resume k 41))))

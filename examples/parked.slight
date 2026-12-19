;; How much does a parked process cost? Fork N processes that each yield
;; once, then look at the heap with --stats while they are all parked.

(defun spawn (thunk) (lambda () (handle (lambda () (do (thunk) '(done))) list)))

;; Start n processes and keep each one's (payload k) event in a list.
(defun park (n acc)
  (if (= n 0) acc
      (park (- n 1) (cons ((spawn (lambda () (perform 'wait)))) acc))))

(define parked (park 100000 '()))
(print 'parked)

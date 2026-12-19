;; A generator is a thunk that performs (yield x). Running it under the
;; handler `list` turns each perform into a plain value: (payload k).

(defun start (thunk) (handle (lambda () (do (thunk) '(done))) list))
(defun next (k) (resume k '()))

(defun take (n event)
  (if (= n 0) '()
  (if (eq? (car event) 'done) '()
      (cons (car (cdr (car event)))
            (take (- n 1) (next (car (cdr event))))))))

(defun count-from (i)
  (do (perform (list 'yield i))
      (count-from (+ i 1))))

(print (take 10 (start (lambda () (count-from 1)))))

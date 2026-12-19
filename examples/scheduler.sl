;; A round-robin scheduler with no mutation: the run queue and the log are
;; arguments of the loop. Each queue entry is a thunk that runs a process
;; until its next effect and returns that effect as (payload k), or (done).

(defun append (a b) (if (null? a) b (cons (car a) (append (cdr a) b))))
(defun reverse (xs acc) (if (null? xs) acc (reverse (cdr xs) (cons (car xs) acc))))

(defun spawn (thunk) (lambda () (handle (lambda () (do (thunk) '(done))) list)))
(defun wake (k) (lambda () (resume k '())))

(defun sched (queue log)
  (if (null? queue) (reverse log '())
      (dispatch ((car queue)) (cdr queue) log)))

(defun dispatch (event queue log)
  (if (eq? (car event) 'done) (sched queue log)
      (on-effect (car event) (car (cdr event)) queue log)))

(defun on-effect (eff k queue log)
  (if (eq? (car eff) 'yield) (sched (append queue (list (wake k))) log)
  (if (eq? (car eff) 'emit)  (sched (cons (wake k) queue) (cons (car (cdr eff)) log))
  (if (eq? (car eff) 'fork)  (sched (append queue (list (wake k) (spawn (car (cdr eff))))) log)
      (perform eff)))))

(defun worker (name i n)
  (if (< n i) '()
      (do (perform (list 'emit (list name i)))
          (perform '(yield))
          (worker name (+ i 1) n))))

(print (sched (list (spawn (lambda ()
                (do (perform (list 'fork (lambda () (worker 'ping 1 3))))
                    (perform (list 'fork (lambda () (worker 'pong 1 3))))))))
              '()))

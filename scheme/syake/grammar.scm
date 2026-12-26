;;; syake/grammar — 足した言語の文法を取ってきて作る（M-x install-language-grammar。docs/concept-r4.md §7-1）
;;;
;;; emacs の treesit-install-language-grammar に当たる。init.scm の define-language に source を書いておくと、その場所から
;;; 取る。無ければ尋ねる。取ってきて作り、置く所は Rust（install-grammar!）。
;;;
;;;   (define-language zig "Zig"
;;;     (extensions "zig")
;;;     (source "https://github.com/tree-sitter-grammars/tree-sitter-zig"))

(provide grammar-install)

(define (grammar-find name)
  (let loop ([ls (custom-languages)])
    (cond [(null? ls) #f] [(equal? (hash-ref (car ls) 'name) name) (car ls)] [else (loop (cdr ls))])))

;; リストの n 番目（無ければ #f）
(define (grammar-nth ls n)
  (cond [(null? ls) #f] [(= n 0) (car ls)] [else (grammar-nth (cdr ls) (- n 1))]))

(define (grammar-start! lang source)
  (let ([label (hash-ref lang 'label)])
    (message (tr "Building the grammar of {language}…" 'language label))
    (install-grammar! (hash-ref lang 'grammar) (car source) (grammar-nth source 1) (grammar-nth source 2)
                      (lambda (ok why)
                        (cond
                          [(not ok) (message (tr "Cannot install the grammar of {language}: {error}" 'language label 'error why))]
                          [(equal? ok 'restart)
                           (message (tr "Installed the grammar of {language}. Restart syake to use the new one" 'language label))]
                          [else (message (tr "Installed the grammar of {language}" 'language label))])))))

;; 文法のライブラリは syake の中で動くプログラムなので、どこから取るかを見せて確かめる
(define (grammar-confirm lang source)
  (let ([label (hash-ref lang 'label)] [url (car source)])
    (y-or-n-p (if (hash-ref lang 'installed)
                  (tr "Build the grammar of {language} from {url} and replace the installed one? " 'language label 'url url)
                  (tr "Build the grammar of {language} from {url} and load it into syake? " 'language label 'url url))
              (lambda (yes) (when yes (grammar-start! lang source))))))

;; 名前の言語の文法を入れる（source が無ければ、場所を尋ねる）
(define (grammar-install name)
  (let ([lang (grammar-find name)])
    (cond
      [(not lang) (user-error (tr "{name} is not a language added with define-language" 'name name))]
      [(null? (hash-ref lang 'source))
       (read-string (tr "Git repository of the grammar (https://…): ")
                    (lambda (url) (unless (equal? url "") (grammar-confirm lang (list url))))
                    '(history . "grammar"))]
      [else (grammar-confirm lang (hash-ref lang 'source))])))

;;;###autoload
(define-command! "install-language-grammar" "Fetch and build the tree-sitter grammar of a language you added"
  (lambda ()
    (let* ([names (map (lambda (l) (hash-ref l 'name)) (custom-languages))]
           [here (buffer-language (current-buffer))])
      (if (null? names)
          (user-error (tr "No language is added yet (write define-language in init.scm first)"))
          (completing-read (tr "Install the grammar of: ")
                           names
                           grammar-install
                           (cons 'default (if (and here (member here names)) here (car names))))))))

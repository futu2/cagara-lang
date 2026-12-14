" Syntax highlighting for Cagara (`.cagara`).

if exists("b:current_syntax")
  finish
endif

syn keyword cagaraImport   import as
syn keyword cagaraKeyword  sql case let
syn keyword cagaraBoolean  true false
syn keyword cagaraType     query expr row mapValue const col agg win maybe list int float string bool date timestamp sortkey winspec bound frame

syn region  cagaraString   start=+"+ skip=+\\.+ end=+"+ contains=cagaraEscape,cagaraPlaceholder
syn match   cagaraEscape   +\\.+ contained
syn match   cagaraPlaceholder "\$\d\+" contained

syn match   cagaraColumn   "\.[<>]\=\h\w*"
syn match   cagaraFloat    "\<\d\+\.\d\+\([eE][+-]\=\d\+\)\=\>"
syn match   cagaraNumber   "\<\d\+\>"
syn match   cagaraOpName   "\<_[^a-zA-Z0-9_\s]\+_"
syn match   cagaraArrow    "=>\|->"
" Character classes rather than a list of spellings: a new entry in the
" compiler's fixed operator table is highlighted without touching this file.
syn match   cagaraOperator "&[=!<>*/%|?$^~+.\-]*\|[=!<>*/%|?$^~]\+\|[+-]"
" A top-level name at column 0, before its signature or body.
syn match   cagaraDef      "^\(\h\w*\|_[^a-zA-Z0-9_\s]\+_\)\ze\s*\(:\|=[^=]\)"

" Comments, after the operator and definition rules: at the same start position
" Vim gives the later item precedence, and `--` would otherwise be picked up by
" the single-character `+`/`-` operator match.
" `--` to the end of the line. `#` is only the manifest's comment.
syn match   cagaraComment  "--.*$" contains=@Spell
" `{- … -}`: the block comment, which nests, so a block may enclose another.
syn region  cagaraComment  start="{-" end="-}" contains=@Spell,cagaraComment

hi def link cagaraImport      Include
hi def link cagaraKeyword     Keyword
hi def link cagaraFixity      Keyword
hi def link cagaraBoolean     Boolean
hi def link cagaraType        Type
hi def link cagaraComment     Comment
hi def link cagaraString      String
hi def link cagaraEscape      SpecialChar
hi def link cagaraPlaceholder Special
hi def link cagaraColumn      Identifier
hi def link cagaraFloat       Float
hi def link cagaraNumber      Number
hi def link cagaraOpName      Function
hi def link cagaraArrow       Operator
hi def link cagaraOperator    Operator
hi def link cagaraDef         Function

let b:current_syntax = "cagara"

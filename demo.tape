# Record the README GIF: brew install vhs && vhs demo.tape
Output demo.gif
Set FontSize 18
Set Width 1100
Set Height 520
Set Theme "Dracula"
Hide
Type "cd examples/cart-nan && alias redshot=../../scripts/redshot && clear" Enter
Show
Type "redshot new cart-nan.png" Enter Sleep 1.5s
Type `sed -i '' 's/^Observed: .*/Observed: "$NaN"/; s/^Expected: .*/Expected: "$42.00"/' .redshot/cases/cart-nan/spec.md` Enter
Type "redshot freeze cart-nan" Enter Sleep 1.5s
Type "redshot run cart-nan tests/cart-nan.spec.mjs" Enter Sleep 6s
Type `echo '{"tool_name":"Edit","tool_input":{"file_path":"tests/cart-nan.spec.mjs"}}' | redshot hook` Enter Sleep 3s

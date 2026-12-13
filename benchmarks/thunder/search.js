const tab = cua.createTab("https://en.wikipedia.org/wiki/Main_Page", {emit:false});
let st = tab.getState({emit:false, full:true});
const box = Number(st.match(/(\d+) (?:searchbox|textbox|combobox) Search Wikipedia/)[1]);
const t0 = Date.now();
tab.fill(box, QUERY); tab.pressKey("Enter");
st = tab.getState({emit:false, full:true});
const ms = Date.now() - t0;
const h = (st.match(/heading \(h1\) ([^\n]*)/) || [])[1];
tab.close();
JSON.stringify({ms, heading: h, chars: st.length, lines: st.split("\n").length})

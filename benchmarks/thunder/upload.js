const tab = cua.createTab(BASE.replace("RUN", RUNID), {emit:false});
let st = tab.getState({emit:false, full:true});
const t0 = Date.now();
const f = Number(st.match(/(\d+) file upload/)[1]);
const names = tab.setFiles(f, [LEDGER]);
tab.click(Number(st.match(/(\d+) button Import ledger/)[1]));
st = tab.getState({emit:false});
const ms = Date.now() - t0;
tab.close();
JSON.stringify({ms, names, ok: st.includes("Ledger verified")})

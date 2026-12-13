const tab = cua.createTab(BASE.replace("RUN", RUNID), {emit:false});
let st = tab.getState({emit:false, full:true});
const t0 = Date.now();
const d = tab.download(Number(st.match(/(\d+) link Download ledger/)[1]));
const ms = Date.now() - t0;
tab.close();
JSON.stringify({ms, d})

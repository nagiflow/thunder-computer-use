const tab = cua.createTab(BASE.replace("RUN", RUNID), {emit:false});
let st = tab.getState({emit:false, full:true});
const id = (re, s=st) => { const m = s.match(re); if (!m) throw new Error("no match "+re+"\n"+s); return Number(m[1]); };
const acct = id(/(\d+) textbox Account/), search = id(/(\d+) button Search tickets/);
const t0 = Date.now();
tab.fill(acct, "Northwind"); tab.click(search);
st = tab.getState({emit:false, full:true});
tab.click(id(/(\d+) button 4281 Northwind/));
st = tab.getState({emit:false, full:true});
tab.selectOption(id(/(\d+) combobox Team/), "Billing");
tab.selectOption(id(/(\d+) combobox Priority/), "High");
tab.fill(id(/(\d+) textbox Internal note/), "Duplicate charge on INV-205");
tab.click(id(/(\d+) checkbox Follow up/));
tab.click(id(/(\d+) button Save ticket/));
st = tab.getState({emit:false, full:true});
const ms = Date.now() - t0;
tab.close();
JSON.stringify({ms, ok: st.includes("Ticket saved"), chars: st.length})

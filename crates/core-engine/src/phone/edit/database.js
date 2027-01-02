// --- databases
const Data=(()=>{
  let tables=[],table=null,look={q:"",in:null,by:null,down:false,from:0},rows=[],total=null,grid=null,asked=0,sqlText="";
  const may=()=>F.change&&!!table&&table.keys;
  const shown=v=>v===null?{text:"NULL",cls:"empty"}:typeof v==="string"?{text:v.replace(/\s*\n\s*/g," ↵ ")}:v.n!==undefined?{text:v.n}:v.t!==undefined?{text:v.t+"…"}:{text:T.bytes(size(v.b)),cls:"empty"};
  const kept=r=>toast(r.kept?T.savedKept:T.savedGone);
  async function open(){const d=await api(at("tables"));F.change=d.change;tables=d.tables;F.dirty=false;if(tables.length===1)openTable(tables[0]);else home()}
  function home(){
    table=null;grid=null;$("foot").replaceChildren();$("bar").replaceChildren();
    const one=t=>{const b=el("button","",icon(t.view?I.look:I.table),el("span","",el("bdi","",t.name),el("small","",t.view?T.view:t.rows===null?T.manyRows:T.rows(t.rows))),icon(isArabic?I.back:I.forth));b.onclick=()=>{openTable(t);layer(home)};return b};
    const list=el("div","list"),real=tables.filter(t=>!t.view),views=tables.filter(t=>t.view);
    if(real.length)list.append(el("h2","",T.tables),el("div","acts",...real.map(one)));if(views.length)list.append(el("h2","",T.views),el("div","acts",...views.map(one)));
    if(!tables.length)list.append(el("p","tell note",T.noTables));
    $("work").replaceChildren(list);head();
  }
  function openTable(t){table=t;look={q:"",in:null,by:null,down:false,from:0};rows=[];total=null;grid=null;
    const f=el("input"),clear=tool(I.cross,T.cancel,()=>{f.value="";set({q:""})});let timer=0;f.type="search";f.placeholder=T.search;f.dir="auto";f.autocomplete="off";f.enterKeyHint="search";f.setAttribute("aria-label",T.search);
    f.oninput=()=>{clearTimeout(timer);timer=setTimeout(()=>set({q:f.value}),300)};f.onkeydown=e=>{if(e.key==="Enter")f.blur()};clear.hidden=true;
    const box=el("div","find",f,clear,may()&&tool(I.add,T.newRow,newRow)||null),holder=el("div","data");holder.id="rows";
    $("work").replaceChildren(el("div","data",box,holder));openTable.clear=clear;load();head();
  }
  function set(patch){Object.assign(look,{from:0},patch);openTable.clear.hidden=!look.q;load(true)}
  async function load(top){
    const mine=++asked,holder=$("rows");
    if(!rows.length)holder.replaceChildren(el("p","tell note",T.loading));
    try{
      const d=await api(at("rows",{table:table.name,q:look.q||null,in:look.in,by:look.by,down:look.down?1:null,from:look.from}));if(mine!==asked)return;
      rows=d.rows;total=d.total;if(!rows.length&&look.from){look.from=0;return load(top)}draw(top);
    }catch(x){if(mine===asked){rows=[];holder.replaceChildren(el("p","tell",x.message));pager()}}
  }
  function draw(top){
    const holder=$("rows"),cols=table.columns;if(!rows.length){holder.replaceChildren(el("p","tell note",T.noRows));grid=null;pager();return}
    const need=cols.map((c,i)=>{let m=c.name.length+2;for(const r of rows)m=Math.max(m,Math.min(40,shown(r[1][i]).text.length));return Math.min(280,Math.max(56,m*8.2+18))});
    const old=grid,spot=old&&!top?[old.box.scrollLeft,old.box.scrollTop]:null;
    grid=new Grid({rows:rows.length,cols:cols.length,zoom:old?old.zoom:1,width:c=>need[c],height:()=>36,side:Math.max(40,String(look.from+rows.length).length*9+16),sideOf:r=>String(look.from+r+1),rtl:/^[^a-z]*[\u0600-\u06ff]/i.test(cols[0].name),
      head:c=>[el("bdi","",cols[c].name),look.by===c?icon(look.down?I.down:I.up):""],cell:(r,c)=>{const s=shown(rows[r][1][c]);return{text:s.text,cls:s.cls}},onTap:(r,c)=>openValue(r,c),onHead:columnMenu,onSide:rowMenu});
    holder.replaceChildren(grid.box);grid.draw(true);if(spot)grid.box.scrollTo(spot[0],spot[1]);pager();
  }
  function pager(){
    const f=$("foot"),end=look.from+rows.length,more=total===null?rows.length===100:end<total;f.className="";
    const go=(d,text,to,off)=>{const b=tool(d,text,()=>{look.from=to;load(true)});b.disabled=off;return b};
    f.replaceChildren(el("div","pages",go(isArabic?I.forth:I.back,T.prev,Math.max(0,look.from-100),!look.from),el("span","note",rows.length?ltrText(T.pages(look.from+1,end,total===null?null:total.toLocaleString("en"))):""),go(isArabic?I.back:I.forth,T.next,look.from+100,!more)));
  }
  const ltrText=t=>el("bdi","",t);
  function columnMenu(c){
    const k=table.columns[c],note=[k.kind,k.key&&T.key,k.required&&T.required,k.computed&&T.computed].filter(Boolean).join(" · ");
    menu(k.name,note,[act(I.up,T.sortUp,()=>set({by:c,down:false})),act(I.down,T.sortDown,()=>set({by:c,down:true})),look.by!==null&&act(I.table,T.noSort,()=>set({by:null,down:false})),look.in===c?act(I.find,T.everywhere,()=>set({in:null})):act(I.find,T.onlyHere,()=>{set({in:c});$("work").querySelector("input").focus()})]);
  }
  function rowMenu(r){
    const row=rows[r];
    sheet(s=>{
      s.append(el("h3","",T.row+" "+(look.from+r+1)));const box=el("div","acts");
      table.columns.forEach((c,i)=>{const v=shown(row[1][i]),b=el("button","",el("span","",el("small","note",c.name),el("span",v.cls||"",v.text||"\u00a0")));b.style.cssText="display:block";b.onclick=async()=>{await back();openValue(r,i)};b.lastChild.firstChild.style.display="block";box.append(b)});s.append(box);
      if(may()&&row[0]!==null){const b=el("button","big danger",T.delRow);b.style.marginTop="12px";b.onclick=async()=>{await back();menu(T.delRowAsk,"",[act(I.del,T.del,()=>tries(async()=>{kept(await post(at("erase",{table:table.name}),row[0]));recount();load()}),"bad"),act(I.cross,T.cancel,()=>{})])};s.append(b)}
    });
  }
  // The start shows how many rows there are.
  const recount=()=>api(at("tables")).then(d=>{tables=d.tables;const t=table&&tables.find(t=>t.name===table.name);if(t)table=t}).catch(()=>{});
  function openValue(r,c){
    const row=rows[r],col=table.columns[c],short=row[1][c],where={table:table.name,key:row[0],column:c},can=may()&&row[0]!==null&&!col.computed;
    const note=[col.kind,col.key&&T.key,col.computed&&T.computed].filter(Boolean).join(" · ");
    const shownAs=v=>sheet(s=>{
      s.append(el("h3","",col.name),el("p","note",note||"\u00a0"));
      if(v.kind==="picture"||v.kind==="blob"){
        if(v.kind==="picture"){const m=el("img","pic");m.src=at("bytes",where);m.alt=col.name;s.append(m)}
        const b=el("button","big second",T.saveBytes+" ("+size(v.size)+")");b.onclick=()=>download(at("bytes",where),col.name);s.append(b);return}
      const area=el("textarea");area.value=v.text;area.rows=Math.min(12,Math.max(2,Math.ceil(v.text.length/38)+v.text.split("\n").length-1));area.readOnly=!can;area.dir="auto";area.style.resize="vertical";area.setAttribute("aria-label",col.name);
      let isNull=v.kind==="null";area.placeholder=isNull?"NULL":"";
      const nothing=el("button","big second",T.noValue);nothing.setAttribute("aria-pressed",isNull);nothing.onclick=()=>{isNull=!isNull;nothing.setAttribute("aria-pressed",isNull);area.value=isNull?"":v.text;area.placeholder=isNull?"NULL":""};area.oninput=()=>{isNull=false;nothing.setAttribute("aria-pressed",false)};
      const copy=el("button","big second",T.copyAll);copy.onclick=()=>toast(copyText(area.value)?T.copied:T.broken);s.append(area);
      if(!can){s.append(copy);return}
      const ok=el("button","big",T.save);ok.onclick=async()=>{
        // The text that is typed stays until it is saved.
        ok.disabled=true;try{const r=await post(at("set",{...where,null:isNull?1:null}),isNull?"":area.value);await back();kept(r);load()}catch(x){toast(x.message);ok.disabled=false}};
      if(!col.required)s.append(nothing,el("div","","\u00a0"));s.append(el("div","pair",copy,ok));
    });
    if(typeof short==="string")shownAs({kind:"text",text:short});else if(short===null)shownAs({kind:"null",text:""});else if(short.n!==undefined)shownAs({kind:"number",text:short.n});
    else if(row[0]===null)shownAs({kind:"text",text:short.t??T.bytes(size(short.b))});else tries(async()=>shownAs(await api(at("value",where))));
  }
  function newRow(){
    sheet(s=>{
      s.append(el("h3","",T.newRow),el("p","note",table.name));const fields=[];
      table.columns.forEach((c,i)=>{if(c.computed)return;const a=el("textarea");a.rows=1;a.dir="auto";a.setAttribute("aria-label",c.name);a.placeholder=c.default!==null?c.default:c.key&&/int/i.test(c.kind)?T.auto:c.required?T.required:"NULL";a.oninput=()=>{a.touched=true;a.style.height="auto";a.style.height=Math.min(160,a.scrollHeight+2)+"px"};fields.push([i,a]);s.append(el("div","field",el("label","",el("bdi","",c.name),el("span","note",c.kind)),a))});
      const ok=el("button","big",T.save),no=el("button","big second",T.cancel);no.onclick=()=>history.back();
      ok.onclick=async()=>{ok.disabled=true;try{const r=await post(at("insert",{table:table.name}),fields.filter(([,a])=>a.touched&&a.value!=="").map(([i,a])=>i+"="+encodeURIComponent(a.value)).join("&"));await back();kept(r);recount();load()}catch(x){toast(x.message);ok.disabled=false}};
      s.append(el("div","pair",no,ok));
    });
  }
  function runSql(){
    sheet(s=>{
      const a=el("textarea","sql"),out=el("div"),ok=el("button","big",T.run);a.rows=4;a.value=sqlText;a.placeholder=table?`SELECT * FROM "${table.name}"`:T.runHint;a.autocapitalize="off";a.spellcheck=false;a.setAttribute("autocorrect","off");a.setAttribute("aria-label",T.sql);
      ok.onclick=async()=>{sqlText=a.value.trim()||a.placeholder;a.value=sqlText;ok.disabled=true;out.replaceChildren(el("p","note",T.loading));
        try{const r=await post(at("run"),sqlText);out.replaceChildren();
          if(r.changed!==null){out.append(el("p","note",T.ran(r.changed)));recount();if(table)load()}
          if(r.columns.length){const g=new Grid({rows:r.rows.length,cols:r.columns.length,width:c=>Math.min(240,Math.max(60,8.2*r.rows.slice(0,80).reduce((m,x)=>Math.max(m,shown(x[1][c]).text.length),r.columns[c].length)+18)),height:()=>32,head:c=>r.columns[c],cell:(x,c)=>{const v=shown(r.rows[x][1][c]);return{text:v.text,cls:v.cls}},onTap:(x,c)=>toast(shown(r.rows[x][1][c]).text)});g.box.style.cssText="height:45vh;border:1px solid var(--line);border-radius:12px;margin-top:12px";
            out.append(...(r.cut?[el("p","note",T.cut(r.rows.length))]:[]),r.rows.length?g.box:el("p","note",T.noRows));if(r.rows.length)g.draw(true)}
        }catch(x){out.replaceChildren(el("p","bad",x.message))}ok.disabled=false};
      s.append(el("h3","",T.sql),el("p","note",F.change?T.runNote:T.runRead),a,ok,out);
    });
  }
  const give=(format,t,found)=>download(at("export",{format,...(t?{table:t.name,...(found?{q:look.q||null,in:look.in}:{}),by:look.by,down:look.down?1:null}:{})}),"");
  function exportMenu(found){menu(T.exportTable+": "+table.name,found?T.onlyFound:T.allRows,[act(I.table,T.csv,()=>give("csv",table,found)),act(I.format,T.json,()=>give("json",table,found)),act(I.words,T.sqlFile,()=>give("sql",table,found)),look.q&&act(I.find,found?T.allRows:T.onlyFound,()=>exportMenu(!found))])}
  const structure=()=>sheet(s=>{s.append(el("h3","",T.structure));for(const t of table?[table]:tables)s.append(el("p","note",t.name),el("pre","sql",t.sql))});
  return{isLive:true,open,about:()=>table?table.name:"",menu:()=>[act(I.run,T.sql,runSql),table&&may()&&act(I.add,T.newRow,newRow),act(I.info,T.structure,structure),table&&act(I.table,T.exportTable,()=>exportMenu(!!look.q&&rows.length>0)),act(I.words,T.exportAll,()=>give("sql",null))]};
})();

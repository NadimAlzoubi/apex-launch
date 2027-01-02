// --- Word
const Word=(()=>{
  const RPR="rStyle rFonts b bCs i iCs caps smallCaps strike dstrike outline shadow emboss imprint noProof snapToGrid vanish webHidden color spacing w kern position sz szCs highlight u effect bdr shd fitText vertAlign rtl cs em lang eastAsianLayout specVanish oMath".split(" ");
  const PPR="pStyle keepNext keepLines pageBreakBefore framePr widowControl numPr suppressLineNumbers pBdr shd tabs suppressAutoHyphens kinsoku wordWrap overflowPunct topLinePunct autoSpaceDE autoSpaceDN bidi adjustRightInd snapToGrid spacing ind contextualSpacing mirrorIndents suppressOverlap jc textDirection textAlignment textboxTightWrap outlineLvl divId cnfStyle rPr sectPr pPrChange".split(" ");
  const HIGH={yellow:"ff0",green:"0f0",cyan:"0ff",magenta:"f0f",blue:"00f",red:"f00",darkBlue:"00008b",darkCyan:"008b8b",darkGreen:"006400",darkMagenta:"8b008b",darkRed:"8b0000",darkYellow:"808000",darkGray:"a9a9a9",lightGray:"d3d3d3",black:"000",white:"fff"};
  let pack,main,doc,ns,pre,rich,paper,styles,defaults,normal,colours,numbers,links,controls=new Map(),fields=[],B=[],zoom=1;
  const on=n=>n?!/^(0|false|off)$/.test(att(n,"val")||""):undefined;
  const make=(name,attrs={})=>{const e=doc.createElementNS(ns,pre+name);for(const[k,v]of Object.entries(attrs))e.setAttributeNS(ns,pre+k,v);return e};
  const colour=(n,a="val",t="themeColor")=>{const v=att(n,a),theme=att(n,t);if(theme&&colours[theme]===undefined&&(!v||v==="auto"))return undefined;if(v&&v!=="auto")return v;return theme?colours[theme]:undefined};
  function runLook(rPr){
    const o={};if(!rPr)return o;const g=n=>kid(rPr,n),set=(k,v)=>{if(v!==undefined&&v!==null)o[k]=v};
    set("b",on(g("b")));set("i",on(g("i")));set("s",on(g("strike"))??on(g("dstrike")));set("caps",on(g("caps")));set("small",on(g("smallCaps")));set("hid",on(g("vanish")));set("rtl",on(g("rtl")));
    if(g("u"))o.u=att(g("u"),"val")!=="none";if(g("color"))o.c=colour(g("color"))??null;if(g("sz"))o.sz=att(g("sz"),"val")/2;if(g("szCs"))o.szCs=att(g("szCs"),"val")/2;set("bCs",on(g("bCs")));set("iCs",on(g("iCs")));
    if(g("highlight"))o.h=HIGH[att(g("highlight"),"val")]||null;else if(g("shd")){const v=colour(g("shd"),"fill","themeFill");if(v)o.h=v}
    if(g("vertAlign"))o.v=att(g("vertAlign"),"val");const f=g("rFonts");if(f){set("font",att(f,"ascii")||att(f,"hAnsi"));set("fontCs",att(f,"cs"))}return o}
  function paraLook(pPr){
    const o={};if(!pPr)return o;const g=n=>kid(pPr,n),jc=att(g("jc"),"val");if(jc)o.al={left:"start",start:"start",right:"end",end:"end",center:"center",both:"justify",distribute:"justify"}[jc]||"start";
    const bidi=on(g("bidi"));if(bidi!==undefined)o.rtl=bidi;const i=g("ind");if(i){const v=(...n)=>{for(const k of n)if(att(i,k)!==null)return att(i,k)/20};const s=v("start","left"),e=v("end","right"),h=v("hanging"),f=v("firstLine");if(s!==undefined)o.is=s;if(e!==undefined)o.ie=e;if(h!==undefined)o.first=-h;else if(f!==undefined)o.first=f}
    const s=g("spacing");if(s){if(att(s,"before"))o.before=att(s,"before")/20;if(att(s,"after"))o.after=att(s,"after")/20;if(att(s,"line")&&(att(s,"lineRule")||"auto")==="auto")o.line=att(s,"line")/240}
    const n=g("numPr");if(n)o.num={id:att(kid(n,"numId"),"val"),level:+(att(kid(n,"ilvl"),"val")||0),own:!!kid(n,"ilvl")};if(g("shd")){const v=colour(g("shd"),"fill","themeFill");if(v)o.h=v}return o}
  function styleOf(id,seen=0){
    const s=styles.get(id);if(!s||seen>12)return{r:{},p:{}};if(s.done)return s.done;const up=s.up?styleOf(s.up,seen+1):{r:{},p:{}};
    return s.done={r:{...up.r,...runLook(kid(s.node,"rPr"))},p:{...up.p,...paraLook(kid(s.node,"pPr"))}}}
  const paraStyle=(node,change)=>change.st!==undefined?change.st:att(way(node,"pPr","pStyle"),"val")||normal;
  // Everything that counts for a paragraph, the nearest last.
  function paraOf(node,change={}){
    const st=styleOf(paraStyle(node,change)),own=paraLook(kid(node,"pPr")),o={...defaults.p,...st.p};const num=own.num||st.p.num;let level={};
    if(num&&num.id&&num.id!=="0"){const l=numbers.level(num.id,num.level);if(l)level=l.look}
    Object.assign(o,own.num?level:{},...(own.num?[]:[{...level,...st.p}]),own,change);o.num=num&&num.id!=="0"?num:null;return o}
  function look(run,me){
    const rPr=run&&run.localName==="rPr"?run:kid(run,"rPr"),p=me&&me.node||null,st=p?styleOf(paraStyle(p,{})):{r:{}},rs=att(kid(rPr,"rStyle"),"val"),o={...defaults.r,...st.r,...(rs?styleOf(rs).r:{}),...runLook(rPr)};
    if(o.rtl){if(o.szCs)o.sz=o.szCs;o.b=o.bCs??o.b;o.i=o.iCs??o.i;if(o.fontCs)o.font=o.fontCs}return o}
  const css=o=>[o.b?"font-weight:700":"font-weight:400",o.i?"font-style:italic":"font-style:normal",(o.u||o.s)&&`text-decoration:${[o.u&&"underline",o.s&&"line-through"].filter(Boolean).join(" ")}`,o.c&&`color:#${o.c}`,o.sz&&`font-size:calc(${o.v==="superscript"||o.v==="subscript"?o.sz*.65:o.sz}pt*var(--zoom,1))`,o.h&&`background:#${o.h}`,o.v==="superscript"?"vertical-align:super":o.v==="subscript"&&"vertical-align:sub",o.caps&&"text-transform:uppercase",o.small&&"font-variant:small-caps",o.hid&&"opacity:.45",o.font&&`font-family:"${o.font.replace(/["\\;]/g,"")}",Calibri,Arial,sans-serif`].filter(Boolean).join(";");
  const roman=n=>{let s="";for(const[v,t]of[[1000,"m"],[900,"cm"],[500,"d"],[400,"cd"],[100,"c"],[90,"xc"],[50,"l"],[40,"xl"],[10,"x"],[9,"ix"],[5,"v"],[4,"iv"],[1,"i"]])while(n>=v){s+=t;n-=v}return s};
  const counted=(n,f)=>{const abc="abcdefghijklmnopqrstuvwxyz",alpha="أبتثجحخدذرزسشصضطظعغفقكلمنهوي",abjad="أبجدهوزحطيكلمنسعفصقرشتثخذضظغ",l=(s,n)=>s[(n-1)%s.length].repeat(Math.ceil(n/s.length));
    return{lowerLetter:l(abc,n),upperLetter:l(abc,n).toUpperCase(),lowerRoman:roman(n),upperRoman:roman(n).toUpperCase(),arabicAlpha:l(alpha,n),arabicAbjad:l(abjad,n),decimalZero:String(n).padStart(2,"0"),none:"",bullet:"•"}[f]??String(n)};
  function readNumbers(d){
    const kinds=new Map(),nums=new Map();if(d){for(const a of kids(d.documentElement,"abstractNum"))kinds.set(att(a,"abstractNumId"),a);for(const n of kids(d.documentElement,"num"))nums.set(att(n,"numId"),n)}const cache=new Map();
    const level=(id,i)=>{const k=id+"/"+i;if(cache.has(k))return cache.get(k);const n=nums.get(id);let a=n&&kinds.get(att(kid(n,"abstractNumId"),"val"));const via=att(kid(a,"numStyleLink"),"val");if(via)for(const b of kinds.values())if(att(kid(b,"styleLink"),"val")===via)a=b;
      const over=kids(n,"lvlOverride").find(o=>+att(o,"ilvl")===i),l=kid(over,"lvl")||kids(a,"lvl").find(l=>+att(l,"ilvl")===i);
      const r=l?{format:att(kid(l,"numFmt"),"val")||"decimal",text:att(kid(l,"lvlText"),"val")??"",start:+(att(kid(over,"startOverride"),"val")??att(kid(l,"start"),"val")??1),look:paraLook(kid(l,"pPr")),colour:runLook(kid(l,"rPr")).c,key:a}:null;cache.set(k,r);return r};
    return{level,any:nums.size>0}}
  function number(){
    if(!numbers.any)return;const counts=new Map();
    for(const p of paper.querySelectorAll("p[data-k]")){
      const me=rich.K[+p.dataset.k],n=me&&me.num,l=n&&numbers.level(n.id,n.level);if(!l){if(p.dataset.num!==undefined)delete p.dataset.num;continue}
      if(!counts.has(l.key))counts.set(l.key,[]);const c=counts.get(l.key);c[n.level]=c[n.level]===undefined?l.start:c[n.level]+1;c.length=n.level+1;
      const t=l.format==="bullet"?(/[\u2022\u25cf\u25cb\u25aa\u2013-]/.test(l.text)?l.text:l.text==="o"?"○":l.text==="\uf0a7"?"▪":"•"):l.text.replace(/%(\d)/g,(_,d)=>{const x=numbers.level(n.id,d-1);return counted(c[d-1]??(x?x.start:1),x?x.format:"decimal")});if(p.dataset.num!==t)p.dataset.num=t}}
  const plain=n=>all(n,"t").map(t=>t.textContent).join("");
  function drawingOf(n){
    const blip=all(n,"blip")[0]||all(n,"imagedata")[0],id=blip&&(att(blip,"embed")||att(blip,"id")),l=id&&links.get(id),ext=all(n,"extent")[0];
    if(l&&!l.isOutside){const m=el("img");m.alt=att(all(n,"docPr")[0],"descr")||T.picture;if(ext)m.style.width=`calc(${att(ext,"cx")/12700}pt*var(--zoom,1))`;pack.picture(l.path).then(u=>{if(u)m.src=u;else m.replaceWith(Object.assign(el("span","chip",T.picture),{contentEditable:"false"}))});later.push([m,l.path]);return m}
    // A drawing is written down twice, for old and for new programs.
    const t=plain(kid(n,"Choice")||n).trim();return el("span","chip"+(t.length>40?" block text":""),all(n,"chart").length?T.chart:t?t.slice(0,400):T.drawing)}
  let later=[];
  const kind={
    props:run=>run?(run.localName==="rPr"?run:kid(run,"rPr"))?.cloneNode(true)||null:null,
    base(node,me){me.node=node;const rPr=way(node,"pPr","rPr");me.num=paraOf(node).num;return rich.runOf(rPr,me)},
    look,css,
    wrapClass:n=>n.localName==="ins"?"new":"",
    child(p,c,me,wrap){
      const k=c.localName;
      if(k==="pPr"||k==="proofErr")return;
      if(k==="r"){for(const x of[...c.children]){const n=x.localName;
          if(n==="t")rich.text(p,c,x.textContent,wrap,me);else if(n==="tab"||n==="ptab")rich.text(p,c,"\t",wrap,me);else if(n==="noBreakHyphen")rich.text(p,c,"\u2011",wrap,me);else if(n==="cr"||(n==="br"&&!["page","column"].includes(att(x,"type"))))rich.text(p,c,"\n",wrap,me);
          else if(n!=="rPr"&&n!=="lastRenderedPageBreak"){
            const own=c.cloneNode(false);if(kid(c,"rPr"))own.append(kid(c,"rPr").cloneNode(true));own.append(x.cloneNode(true));
            let shown=null,group=null;
            if(n==="fldChar"||n==="instrText"){const type=att(x,"fldCharType");if(type==="begin")fields.push("f"+rich.X.length);group=fields[fields.length-1]||"f?"+rich.X.length;if(type==="end")fields.pop()}
            else if(n==="commentReference")group="c"+att(x,"id");else if(n==="br")shown=el("span","break");else if(n==="footnoteReference"||n==="endnoteReference"){shown=el("sup","chip",att(x,"id")||"*");shown.title=T.note}else if(n==="sym")shown=el("span","chip","•");else if(n==="annotationRef"||n==="footnoteRef")shown=null;else shown=drawingOf(x);
            rich.keep(p,own,wrap,shown,group)}}return}
      if(["hyperlink","ins","smartTag","moveTo","fldSimple","customXml","dir","bdo"].includes(k)||(k==="sdt"&&kid(c,"sdtContent"))){const w=rich.add(rich.W,{node:c,parent:wrap});rich.runs(p,k==="sdt"?kid(c,"sdtContent"):c,me,w);return}
      if(k==="sdtPr"||k==="sdtEndPr"||k==="smartTagPr"||k==="customXmlPr")return;
      if(k==="del"||k==="moveFrom"){rich.keep(p,c,wrap,el("span","gone",all(c,"delText").map(t=>t.textContent).join("")));return}
      if(k==="oMath"||k==="oMathPara"){rich.keep(p,c,wrap,el("span","chip",plain(c)||T.formula));return}
      const pair={bookmarkStart:"b",bookmarkEnd:"b",commentRangeStart:"c",commentRangeEnd:"c",permStart:"p",permEnd:"p",moveFromRangeStart:"m",moveFromRangeEnd:"m",moveToRangeStart:"n",moveToRangeEnd:"n"}[k];
      rich.keep(p,c,wrap,null,pair?pair+att(c,"id"):null)},
    dress(p,me,change){
      const o=paraOf(me.node,change),base={...rich.R[me.base].look,...(change.st!==undefined?styleOf(change.st).r:{})},s=p.style;p.dir=o.rtl?"rtl":"ltr";const pt=n=>`calc(${n}pt*var(--zoom,1))`;
      s.cssText=css(base)+`;text-align:${o.al||"start"};margin-top:${pt(Math.min(40,o.before||0))};margin-bottom:${pt(Math.min(40,o.after||0))};margin-inline-start:${pt(Math.min(90,Math.max(0,o.is||0)))};margin-inline-end:${pt(Math.min(60,Math.max(0,o.ie||0)))}`+(o.first?`;text-indent:${pt(o.num?0:o.first)}`:"")+(o.line?`;line-height:${Math.max(1,o.line*1.2).toFixed(2)}`:"")+(o.h?`;background:#${o.h}`:"");
      // Text that only followed the style follows the new one.
      if(change.st!==undefined)p.querySelectorAll("span[data-r]").forEach(e=>{const r=rich.R[+e.dataset.r];if(!r.node)e.style.cssText=css({...defaults.r,...styleOf(change.st).r,...JSON.parse(e.dataset.f||"{}")})})},
    state:(p,me)=>{const o=paraOf(me.node,JSON.parse(p.dataset.p||"{}"));return{al:o.al||"start",rtl:!!o.rtl,st:paraStyle(me.node,JSON.parse(p.dataset.p||"{}"))}},
    dressXml(node,change){
      let pPr=kid(node,"pPr");if(!pPr){pPr=make("pPr");node.prepend(pPr)}const put=(name,attrs)=>{kid(pPr,name)?.remove();if(attrs)place(pPr,make(name,attrs),PPR)};
      if(change.al)put("jc",{val:{start:"left",end:"right",center:"center",justify:"both"}[change.al]});if(change.rtl!==undefined)put("bidi",change.rtl?{}:{val:"0"});if(change.st!==undefined)put("pStyle",change.st?{val:change.st}:null)},
    run(rPr,f,text){
      const out=[],arabic=/[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufeff]/,isRtl=on(kid(rPr,"rtl"));
      // Word asks for letters that go from right to left to be marked.
      const parts=!isRtl&&arabic.test(text)?text.match(/[^A-Za-z]*[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufeff][^A-Za-z]*|[^\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufeff]+/g)||[text]:[text];
      for(const part of parts){
        const r=make("r");let p=rPr?rPr.cloneNode(true):null;const need=()=>p||(p=make("rPr")),put=(name,attrs)=>{const o=kid(need(),name);if(o)o.remove();if(attrs)place(p,make(name,attrs),RPR)};
        if(p){kid(p,"rPrChange")?.remove();kid(p,"ins")?.remove();kid(p,"del")?.remove()}
        for(const[k,names]of[["b",["b","bCs"]],["i",["i","iCs"]],["s",["strike"]]])if(f[k]!==undefined)for(const n of names)put(n,f[k]?{}:{val:"0"});
        if(f.s===false)put("dstrike",null);if(f.u!==undefined)put("u",{val:f.u?"single":"none"});if(f.c!==undefined)put("color",f.c?{val:f.c}:null);if(f.sz)put("sz",{val:Math.round(f.sz*2)}),put("szCs",{val:Math.round(f.sz*2)});
        if(f.h!==undefined){put("highlight",null);put("shd",f.h?{val:"clear",color:"auto",fill:f.h}:null)}if(part!==text||(!isRtl&&arabic.test(part)))if(arabic.test(part))put("rtl",{});
        if(p&&p.childElementCount)r.append(p);
        for(const t of part.split(/(\n|\t)/)){if(!t)continue;if(t==="\n")r.append(make("br"));else if(t==="\t")r.append(make("tab"));else{const e=make("t");e.textContent=t.replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f]/g,"").replace(/\u00a0/g,(m,i)=>m);e.setAttributeNS("http://www.w3.org/XML/1998/namespace","xml:space","preserve");r.append(e)}}
        out.push(r)}
      return out},
    shell(n){const s=n.cloneNode(false);if(n.localName==="sdt"){for(const k of["sdtPr","sdtEndPr"])if(kid(n,k))s.append(kid(n,k).cloneNode(true));const c=kid(n,"sdtContent").cloneNode(false);s.append(c);return{node:s,into:c}}for(const k of["smartTagPr","customXmlPr"])if(kid(n,k))s.append(kid(n,k).cloneNode(true));return{node:s,into:s}},
    clear(node){for(const c of[...node.childNodes])if(c.localName!=="pPr")c.remove()},close(){},
    // The end of a section belongs to the last of both paragraphs.
    twin(node){const t=node.cloneNode(false),p=kid(node,"pPr");if(p){const c=p.cloneNode(true),s=kid(p,"sectPr");if(s)s.remove();t.append(c)}for(const a of[...t.attributes])if(/paraId|textId/.test(a.localName))t.removeAttributeNode(a);return t},
    empty:()=>make("p"),
    syncBlock(e){const b=B[+e.dataset.b];
      if(b.type==="div"){rich.sync(b.into,e);return b.node}
      const rows=[];for(const tr of e.querySelectorAll(":scope>tbody>tr")){let r=B[+tr.dataset.b];if(b.seen.has(r)){const node=rowTwin(r.node);r={type:"row",node};tr.dataset.b=rich.add(B,r)}b.seen.add(r);
        for(const td of tr.children){const i=+td.dataset.i,c=kids(r.node,"tc")[i];if(c)rich.sync(c,td)}rows.push(r.node)}
      b.seen.clear();const now=kids(b.node,"tr");if(now.length!==rows.length||now.some((n,i)=>n!==rows[i])){const after=now.length?now[now.length-1].nextSibling:null;now.forEach(n=>n.remove());rows.forEach(r=>b.node.insertBefore(r,after&&after.parentNode===b.node?after:null))}return b.node},
    arrange(c,list){
      const keep=new Set(["tcPr","sectPr"]),now=[...c.children].filter(n=>!keep.has(n.localName));if(c.localName==="tc"&&(!list.length||list[list.length-1].localName!=="p"))list.push(make("p"));
      if(now.length===list.length&&now.every((n,i)=>n===list[i]))return;now.forEach(n=>n.remove());const end=kid(c,"sectPr");list.forEach(n=>c.insertBefore(n,end))},
    before:()=>number(),
    tools(p){
      const list=[gap(),tool(I.fill,T.fill,()=>pickColour(T.fill,FILLS,h=>rich.format({h})))];
      const st=p&&kind.state(p,rich.K[+p.dataset.k]).st,name=styles.get(st)?.name;const b=el("button","",name||T.style);b.onpointerdown=e=>e.preventDefault();b.style.fontSize="14px";
      b.onclick=()=>menu(T.style,"",[...styles].filter(([,s])=>s.type==="paragraph"&&s.isShown).slice(0,40).map(([id,s])=>act(id===st?I.tick:"M0 0",s.name,()=>rich.setParagraphs({st:id}))));list.push(b);
      const tr=p&&p.closest("tr");if(tr)list.push(gap(),tool(I.add,T.newLine,()=>{rich.commit();const n=tr.cloneNode(true);n.querySelectorAll("p").forEach(p=>p.replaceChildren(el("br")));tr.after(n);rich.commit()}),tr.parentNode.children.length>1&&tool(I.del,T.delLine,()=>{rich.commit();tr.remove();rich.commit()})||"");return list},
  };
  const rowTwin=n=>{const t=n.cloneNode(true);all(t,"vMerge").forEach(v=>v.remove());return t};
  function blocks(to,from){for(const n of from.children){const e=blockOf(n);if(e)to.append(e)}}
  function blockOf(n){
    const k=n.localName;if(k==="p")return rich.paragraph(n);if(k==="tbl")return tableOf(n);if(k==="sectPr"||k==="tcPr")return null;
    if((k==="sdt"&&kid(n,"sdtContent"))||k==="customXml"||k==="ins"){const into=k==="sdt"?kid(n,"sdtContent"):n,d=el("div");d.dataset.b=rich.add(B,{type:"div",node:n,into});for(const c of into.children){const e=blockOf(c);if(e)d.append(e)}return d}
    const shown=/^(bookmark|comment|proofErr|perm|move)/.test(k)?el("i","mark"):el("div","chip block",plain(n)||T.object);const x=rich.add(rich.X,{xml:n.cloneNode(true),live:n,group:null,k:0});shown.dataset.x=x;shown.contentEditable="false";return shown}
  function tableOf(n){
    const t=el("table"),body=el("tbody"),grid=kids(kid(n,"tblGrid"),"gridCol").map(c=>+att(c,"w")||0),whole=grid.reduce((a,b)=>a+b,0);t.append(body);t.dataset.b=rich.add(B,{type:"table",node:n,seen:new Set()});t.style.width=whole>6000||!whole?"100%":`calc(${whole/20}pt*var(--zoom,1))`;t.dir=on(way(n,"tblPr","bidiVisual"))?"rtl":"ltr";const open=[];
    for(const r of kids(n,"tr")){const tr=el("tr");tr.dataset.b=rich.add(B,{type:"row",node:r});let col=+(att(way(r,"trPr","gridBefore"),"val")||0);
      kids(r,"tc").forEach((c,i)=>{const pr=kid(c,"tcPr"),span=+(att(kid(pr,"gridSpan"),"val")||1),m=kid(pr,"vMerge"),w=grid.slice(col,col+span).reduce((a,b)=>a+b,0);
        if(m&&att(m,"val")!=="restart"&&open[col]){open[col].rowSpan++;col+=span;return}
        const td=el("td");td.dataset.i=i;if(span>1)td.colSpan=span;if(whole&&w)td.style.width=w/whole*100+"%";const fill=colour(kid(pr,"shd"),"fill","themeFill");if(fill)td.style.background="#"+fill;const v=att(kid(pr,"vAlign"),"val");if(v)td.style.verticalAlign=v==="center"?"middle":v;
        blocks(td,c);for(let j=col;j<col+span;j++)open[j]=null;if(m)open[col]=td;tr.append(td);col+=span});body.append(tr)}
    return t}
  async function open(data){
    pack=await Package.open(data);main=await pack.main();doc=await pack.xml(main);const root=doc.documentElement;ns=root.namespaceURI;pre=root.prefix?root.prefix+":":"";if(root.localName!=="document")throw new Refused(T.locked);
    links=await pack.rels(main);const of=type=>[...links.values()].find(l=>l.type===type)?.path,load=async type=>of(type)?pack.xml(of(type)):null;
    const s=await load("styles"),th=themeColours(await load("theme"));colours={...th,text1:th.dk1,text2:th.dk2,background1:th.lt1,background2:th.lt2,hyperlink:th.hlink,followedHyperlink:th.folHlink,dark1:th.dk1,light1:th.lt1,dark2:th.dk2,light2:th.lt2};
    styles=new Map();normal=null;for(const n of kids(s&&s.documentElement,"style")){const id=att(n,"styleId"),type=att(n,"type");styles.set(id,{node:n,type,up:att(kid(n,"basedOn"),"val"),name:att(kid(n,"name"),"val")||id,isShown:!!kid(n,"qFormat")&&!on(kid(n,"semiHidden"))});if(type==="paragraph"&&/^(1|true|on)$/.test(att(n,"default")||""))normal=id}
    const d=kid(s&&s.documentElement,"docDefaults");defaults={r:{sz:10,...runLook(way(d,"rPrDefault","rPr"))},p:paraLook(way(d,"pPrDefault","pPr"))};
    numbers=readNumbers(await load("numbering"));controls=new Map();for(const n of all(root,"sdt")){const id=idOf(n);if(id&&bound(n).length)controls.set(id,kid(n,"sdtContent")?.textContent)}rich=new Rich(kind);B=[];fields=[];later=[];
    paper=el("div","paper");paper.style.setProperty("--zoom",zoom);blocks(paper,kid(root,"body"));
    // Pictures have their addresses before anything is compared.
    for(const[m,path]of later){const u=await pack.picture(path);if(u)m.src=u;else{const c=el("span","chip",T.picture);c.dataset.x=m.dataset.x;if(m.dataset.w)c.dataset.w=m.dataset.w;c.contentEditable="false";m.replaceWith(c)}}
    paper.querySelectorAll("p[data-k]").forEach(p=>rich.K[+p.dataset.k].html=p.innerHTML);number();
    const more=[...links.values()].some(l=>/^(header|footer|comments)$/.test(l.type));
    const desk=el("div","desk",paper,more?el("p","note",T.notes):null);if(more)desk.lastChild.style.cssText="text-align:center;padding:0 16px 24px";$("work").replaceChildren(desk);rich.root(paper);rich.drawBar();
    $("foot").replaceChildren(tool(I.smaller,T.smaller,()=>scale(-.1)),tool(I.larger,T.larger,()=>scale(.1)))}
  // A field that is filled from the properties of the document, or shows only
  // what belongs there, keeps what was typed when it lets go of both.
  const idOf=n=>att(way(n,"sdtPr","id"),"val"),bound=n=>["dataBinding","showingPlcHdr"].flatMap(k=>kids(kid(n,"sdtPr"),k));
  function release(){for(const n of all(doc.documentElement,"sdt")){const id=idOf(n);if(controls.has(id)&&controls.get(id)!==kid(n,"sdtContent")?.textContent)bound(n).forEach(x=>x.remove())}}
  const scale=by=>{zoom=Math.min(2.5,Math.max(.5,zoom+by));paper.style.setProperty("--zoom",zoom)};
  return{open,
    async pack(){rich.commit();rich.mend([paper]);rich.begin();rich.sync(kid(doc.documentElement,"body"),paper);rich.resnap();release();pack.putXml(main);return pack.write()},
    canUndo:()=>rich.undoList.length>0,canRedo:()=>rich.redoList.length>0,undo:()=>rich.undo(),redo:()=>rich.redo(),menu:()=>[act(I.words,T.asText,()=>F.dirty?askToLeave():asText())]};
})();

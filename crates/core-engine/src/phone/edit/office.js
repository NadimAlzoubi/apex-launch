// --- Office files: a ZIP file with XML in it. Only what is changed is written
// anew; everything else goes back byte for byte.
const Crc=(()=>{const t=new Uint32Array(256);for(let n=0;n<256;n++){let c=n;for(let k=0;k<8;k++)c=c&1?0xEDB88320^(c>>>1):c>>>1;t[n]=c>>>0}return d=>{let c=~0;for(let i=0;i<d.length;i++)c=t[(c^d[i])&255]^(c>>>8);return~c>>>0}})();
async function pipe(data,through){return new Uint8Array(await new Response(new Blob([data]).stream().pipeThrough(through)).arrayBuffer())}
class Package{
  static async open(data){
    const p=new Package();p.data=data;p.docs=new Map();p.changed=new Map();p.urls=new Map();p.links=new Map();p.entries=new Map();
    const v=new DataView(data.buffer,data.byteOffset,data.byteLength);
    if(data.length<22||v.getUint32(0,true)!==0x04034b50)throw new Refused(T.locked);
    let e=data.length-22;const least=Math.max(0,e-65535);while(e>=least&&v.getUint32(e,true)!==0x06054b50)e--;if(e<least)throw new Refused(T.broken);
    const n=v.getUint16(e+10,true);let at=v.getUint32(e+16,true),total=0;if(at===0xffffffff||n===0xffff)throw new Refused(T.large);
    for(let i=0;i<n;i++){
      if(v.getUint32(at,true)!==0x02014b50)throw new Refused(T.broken);
      const flags=v.getUint16(at+8,true),l=v.getUint16(at+28,true),x=v.getUint16(at+30,true),c=v.getUint16(at+32,true),head=v.getUint32(at+42,true);
      const f={flags,method:v.getUint16(at+10,true),time:v.getUint32(at+12,true),crc:v.getUint32(at+16,true),packed:v.getUint32(at+20,true),size:v.getUint32(at+24,true),outside:v.getUint32(at+38,true)};
      if(flags&1)throw new Refused(T.locked);total+=f.size;if(total>4e8)throw new Refused(T.large);
      f.raw=data.subarray(at+46,at+46+l);f.name=new TextDecoder().decode(f.raw);f.from=head+30+v.getUint16(head+26,true)+v.getUint16(head+28,true);p.entries.set(f.name,f);at+=46+l+x+c;
    }
    return p;
  }
  // Some programs write `/xl/Workbook.xml` in another case.
  entry(name){name=name.replace(/^\//,"");const e=this.entries.get(name);if(e)return e;const low=name.toLowerCase();for(const[n,f]of this.entries)if(n.toLowerCase()===low)return f}
  async bytes(name){
    const f=this.entry(name);if(!f)return null;if(this.changed.has(f.name))return this.changed.get(f.name);const d=this.data.subarray(f.from,f.from+f.packed);
    if(f.method===0)return d;if(f.method!==8)throw new Refused(T.broken);return pipe(d,new DecompressionStream("deflate-raw"))}
  async text(name){const d=await this.bytes(name);if(!d)return null;return new TextDecoder(d[0]===0xff&&d[1]===0xfe?"utf-16le":d[0]===0xfe&&d[1]===0xff?"utf-16be":"utf-8").decode(d)}
  async xml(name){
    if(this.docs.has(name))return this.docs.get(name);const t=await this.text(name);if(t===null)return null;
    const d=new DOMParser().parseFromString(t,"application/xml");if(d.getElementsByTagName("parsererror").length)throw new Refused(T.broken);this.docs.set(name,d);return d}
  async rels(name){
    if(this.links.has(name))return this.links.get(name);const cut=name.lastIndexOf("/"),folder=name.slice(0,cut+1),d=await this.xml(folder+"_rels/"+name.slice(cut+1)+".rels"),map=new Map();
    for(const r of d?d.documentElement.children:[]){const target=r.getAttribute("Target")||"",parts=(target[0]==="/"?target.slice(1):folder+target).split("/"),path=[];for(const p of parts)if(p==="..")path.pop();else if(p!==".")path.push(p);map.set(r.getAttribute("Id"),{type:(r.getAttribute("Type")||"").split("/").pop(),path:path.join("/"),isOutside:r.getAttribute("TargetMode")==="External",target})}
    this.links.set(name,map);return map}
  async main(){for(const r of(await this.rels("")).values())if(r.type==="officeDocument")return r.path;throw new Refused(T.locked)}
  async picture(name){
    if(this.urls.has(name))return this.urls.get(name);const type={png:"image/png",jpg:"image/jpeg",jpeg:"image/jpeg",jpe:"image/jpeg",gif:"image/gif",bmp:"image/bmp",webp:"image/webp",svg:"image/svg+xml"}[name.split(".").pop().toLowerCase()];
    const d=type&&await this.bytes(name),url=d?URL.createObjectURL(new Blob([d],{type})):null;this.urls.set(name,url);return url}
  put(name,text){const f=this.entry(name);this.changed.set(f?f.name:name,typeof text==="string"?new TextEncoder().encode(text):text)}
  remove(name){const f=this.entry(name);if(f)this.changed.set(f.name,null)}
  putXml(name){this.put(name,'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'+new XMLSerializer().serializeToString(this.docs.get(name)).replace(/^<\?xml[^>]*\?>\s*/,""))}
  async write(){
    const parts=[],list=[];let at=0;const names=[...this.entries.keys(),...[...this.changed.keys()].filter(n=>!this.entries.has(n))];
    for(const name of names){
      const f=this.entries.get(name),now=this.changed.get(name);if(now===null)continue;let o;
      if(now){const packed=await pipe(now,new CompressionStream("deflate-raw"));o={flags:0x800,method:8,time:f?f.time:0x5a210000,crc:Crc(now),packed:packed.length,size:now.length,outside:f?f.outside:0,raw:new TextEncoder().encode(name),body:packed}}
      else o={...f,flags:f.flags&~8,body:this.data.subarray(f.from,f.from+f.packed)};
      const h=new DataView(new ArrayBuffer(30));h.setUint32(0,0x04034b50,true);h.setUint16(4,20,true);h.setUint16(6,o.flags,true);h.setUint16(8,o.method,true);h.setUint32(10,o.time,true);h.setUint32(14,o.crc,true);h.setUint32(18,o.packed,true);h.setUint32(22,o.size,true);h.setUint16(26,o.raw.length,true);
      o.at=at;parts.push(h.buffer,o.raw,o.body);at+=30+o.raw.length+o.body.length;list.push(o);
    }
    const start=at;
    for(const o of list){const h=new DataView(new ArrayBuffer(46));h.setUint32(0,0x02014b50,true);h.setUint16(4,20,true);h.setUint16(6,20,true);h.setUint16(8,o.flags,true);h.setUint16(10,o.method,true);h.setUint32(12,o.time,true);h.setUint32(16,o.crc,true);h.setUint32(20,o.packed,true);h.setUint32(24,o.size,true);h.setUint16(28,o.raw.length,true);h.setUint32(38,o.outside,true);h.setUint32(42,o.at,true);parts.push(h.buffer,o.raw);at+=46+o.raw.length}
    const h=new DataView(new ArrayBuffer(22));h.setUint32(0,0x06054b50,true);h.setUint16(8,list.length,true);h.setUint16(10,list.length,true);h.setUint32(12,at-start,true);h.setUint32(16,start,true);parts.push(h.buffer);
    return new Blob(parts);
  }
}
// XML without minding the prefixes.
const kid=(n,name)=>{if(n)for(const c of n.children)if(c.localName===name)return c;return null};
const kids=(n,name)=>n?[...n.children].filter(c=>c.localName===name):[];
const way=(n,...names)=>names.reduce((n,x)=>kid(n,x),n);
const att=(n,name)=>{if(!n)return null;for(const a of n.attributes)if(a.localName===name)return a.value;return null};
const all=(n,name)=>n?[...n.getElementsByTagNameNS("*",name)]:[];
// Put a child where the order of the format wants it.
function place(parent,node,order){const at=order.indexOf(node.localName);for(const c of parent.children){const k=order.indexOf(c.localName);if(k>at){parent.insertBefore(node,c);return node}}parent.append(node);return node}

// --- colours of the theme
function themeColours(doc){const map={};for(const c of way(doc&&doc.documentElement,"themeElements","clrScheme")?.children||[]){const k=c.firstElementChild;map[c.localName]=k?att(k,"lastClr")||att(k,"val")||"000000":"000000"}return map}
// Shade and tint of a drawing are mixed in linear light, as PowerPoint does.
const mixed=(hex,k,v)=>[0,2,4].map(i=>{let c=parseInt(hex.slice(i,i+2),16)/255;c=c<=.04045?c/12.92:((c+.055)/1.055)**2.4;c=k==="shade"?c*v:c*v+1-v;return Math.round((c<=.0031308?c*12.92:1.055*c**(1/2.4)-.055)*255).toString(16).padStart(2,"0")}).join("");
function shade(hex,mods){
  for(const[k,v]of mods)if(k==="shade"||k==="tint")hex=mixed(hex,k,v);
  let[r,g,b]=[0,2,4].map(i=>parseInt(hex.slice(i,i+2),16)/255);const max=Math.max(r,g,b),min=Math.min(r,g,b);let h=0,s=0,l=(max+min)/2;
  if(max!==min){const d=max-min;s=l>.5?d/(2-max-min):d/(max+min);h=max===r?(g-b)/d+(g<b?6:0):max===g?(b-r)/d+2:(r-g)/d+4;h/=6}
  for(const[k,v]of mods){if(k==="lumMod")l*=v;else if(k==="lumOff")l+=v;else if(k==="tintX")l=v<0?l*(1+v):l*(1-v)+v;else if(k==="satMod")s=Math.min(1,s*v)}
  l=Math.min(1,Math.max(0,l));const q=l<.5?l*(1+s):l+s-l*s,p=2*l-q,f=t=>{t=(t+1)%1;return t<1/6?p+(q-p)*6*t:t<.5?q:t<2/3?p+(q-p)*(2/3-t)*6:p};
  return(s?[f(h+1/3),f(h),f(h-1/3)]:[l,l,l]).map(x=>Math.round(x*255).toString(16).padStart(2,"0")).join("")}
const COLOURS=["000000","C00000","E36C09","BF9000","2E7D32","1F6FB2","4B3FA7","8A2BB0","7F7F7F","FFFFFF"],FILLS=["FFFF00","FFE699","C6E0B4","BDD7EE","F8CBAD","D9D2E9","D9D9D9","FF9999"];
function pickColour(title,list,run){sheet(s=>{const box=el("div");box.style.cssText="display:grid;grid-template-columns:repeat(5,1fr);gap:10px;margin:12px 0";for(const c of list){const b=label(el("button"),"#"+c);b.style.cssText=`background:#${c};height:52px;border:1px solid var(--line)`;b.onclick=async()=>{await back();run(c)};box.append(b)}const no=el("button","big second",T.none);no.onclick=async()=>{await back();run(null)};s.append(el("h3","",title),box,no)})}

// --- text with formatting, for Word and PowerPoint. In the page, a paragraph is
// <p data-k>, and in it are only <span data-r> with text and things that are
// kept as they are, [data-x]. The numbers lead to the XML they came from.
class Rich{
  constructor(kind){this.kind=kind;this.K=[];this.R=[];this.X=[];this.W=[];this.undoList=[];this.redoList=[];this.snaps=new Map();this.timer=0;
    this.onSelect=()=>{const s=getSelection();if(s.rangeCount&&this.rootOf(s.anchorNode)){this.lastRange=s.getRangeAt(0).cloneRange();this.drawBar()}};document.addEventListener("selectionchange",this.onSelect)}
  rootOf(n){for(;n;n=n.parentNode)if(this.snaps.has(n))return n;return null}
  add(list,item){list.push(item);return list.length-1}
  root(e){
    e.contentEditable=F.change;e.spellcheck=false;e.setAttribute("autocorrect","on");this.snaps.set(e,[...e.children].map(c=>c.outerHTML));
    e.addEventListener("input",ev=>{if((ev.inputType==="insertParagraph"||this.kind.isEager)&&this.kind.before)this.kind.before();if(!F.dirty)edited();else F.edits++;clearTimeout(this.timer);this.timer=setTimeout(()=>{this.commit();head()},450)});
    e.addEventListener("beforeinput",ev=>{
      if(ev.inputType==="historyUndo"||ev.inputType==="historyRedo"){ev.preventDefault();ev.inputType==="historyUndo"?this.undo():this.redo();head()}
      else if(/^format/.test(ev.inputType)){ev.preventDefault();const k={formatBold:"b",formatItalic:"i",formatUnderline:"u"}[ev.inputType];if(k)this.toggle(k)}
      else if(!ev.isComposing&&/^insert(Text|Paragraph)|^delete/.test(ev.inputType)&&!getSelection().isCollapsed)this.commit()});
    const paste=(ev,t)=>{ev.preventDefault();if(t)document.execCommand("insertText",false,t.replace(/\r\n?/g,"\n"))};
    e.addEventListener("paste",ev=>paste(ev,ev.clipboardData.getData("text/plain")));e.addEventListener("drop",ev=>paste(ev,ev.dataTransfer.getData("text/plain")));
    e.addEventListener("click",ev=>{const a=ev.target.closest("[data-x]");if(a&&a.matches(".chip,img")){const s=getSelection(),r=document.createRange();r.selectNode(a);s.removeAllRanges();s.addRange(r)}});
  }
  // What has changed since the last time, as blocks.
  commit(){
    clearTimeout(this.timer);let any=false;if(this.kind.before)this.kind.before();
    for(const[root,old]of this.snaps){
      const now=[...root.children].map(c=>c.outerHTML),most=Math.min(old.length,now.length);let a=0,z=0;while(a<most&&old[a]===now[a])a++;while(z<most-a&&old[old.length-1-z]===now[now.length-1-z])z++;
      if(a===old.length&&a===now.length)continue;
      this.undoList.push({root,at:a,gone:old.slice(a,old.length-z),came:now.slice(a,now.length-z)});if(this.undoList.length>300)this.undoList.shift();this.redoList=[];this.snaps.set(root,now);any=true}
    if(any)edited();return any}
  step(from,to,back){
    const u=from.pop();if(!u)return;to.push(u);const gone=back?u.came:u.gone,came=back?u.gone:u.came,root=u.root,list=this.snaps.get(root);
    const box=document.createElement("div");box.innerHTML=came.join("");const fresh=[...box.children],old=[...root.children].slice(u.at,u.at+gone.length),next=root.children[u.at+gone.length]||null;
    old.forEach(e=>e.remove());fresh.forEach(e=>root.insertBefore(e,next));list.splice(u.at,gone.length,...came);F.edits++;F.dirty=true;guard();if(this.kind.before)this.kind.before(true);
    const at=fresh[fresh.length-1]||root.children[Math.max(0,u.at-1)];if(at){at.scrollIntoView({block:"nearest"});const r=document.createRange();r.selectNodeContents(at);r.collapse(false);const s=getSelection();s.removeAllRanges();s.addRange(r)}}
  undo(){this.commit();this.step(this.undoList,this.redoList,true)}
  redo(){if(!this.commit())this.step(this.redoList,this.undoList,false)}
  resnap(){for(const root of this.snaps.keys())this.snaps.set(root,[...root.children].map(c=>c.outerHTML))}
  // --- drawing
  paragraph(node){
    const k=this.add(this.K,{node,base:0,html:"",change:""}),me=this.K[k],p=el("p");p.dataset.k=k;me.base=this.kind.base(node,me);
    this.runs(p,node,me,null);if(!p.textContent&&!p.querySelector("[data-x]:not(.mark)"))p.append(el("br"));
    this.kind.dress(p,me,{});me.html=p.innerHTML;me.change="";return p}
  runs(p,node,me,wrap){for(const c of[...node.children])this.kind.child(p,c,me,wrap)}
  text(p,run,text,wrap,me){
    if(!text)return;const r=this.runOf(run,me),last=p.lastChild;
    if(last&&last.nodeType===1&&last.dataset.r===String(r)&&last.dataset.w===(wrap===null?undefined:String(wrap))&&!last.dataset.x){last.append(text);return}
    const s=el("span","",text);s.dataset.r=r;if(wrap!==null){s.dataset.w=wrap;const c=this.kind.wrapClass(this.W[wrap].node);if(c)s.className=c}s.style.cssText=this.kind.css(this.R[r].look);p.append(s)}
  runOf(run,me){const found=run&&run.rich;if(found!==undefined&&found!==null)return found;const r=this.add(this.R,{node:this.kind.props(run),look:this.kind.look(run,me)});if(run)run.rich=r;return r}
  keep(p,xml,wrap,shown,group){const x=this.add(this.X,{xml:xml.cloneNode(true),group:group||null,k:+p.dataset.k}),e=shown||el("i","mark");e.dataset.x=x;if(wrap!==null&&wrap!==undefined)e.dataset.w=wrap;e.contentEditable="false";p.append(e);return e}
  // --- back to XML
  // Marks come in pairs or threes. When a part of them was deleted, the rest
  // would not make sense.
  mend(roots){
    const have=new Map(),groups=new Map();for(const root of roots)root.querySelectorAll("[data-x]").forEach(e=>have.set(+e.dataset.x,e));
    this.X.forEach((x,i)=>{if(x.group){if(!groups.has(x.group))groups.set(x.group,[]);groups.get(x.group).push(i)}});
    const paragraphs=new Map();let last=null;for(const root of roots)root.querySelectorAll("p[data-k]").forEach(p=>{last=p;if(!paragraphs.has(+p.dataset.k))paragraphs.set(+p.dataset.k,p)});
    for(const list of groups.values()){const there=list.filter(i=>have.has(i));if(!there.length||there.length===list.length)continue;
      const keep=have.get(there[there.length-1]).closest("p")||paragraphs.get(this.X[list[0]].k)||last;if(!keep)continue;
      there.forEach(i=>have.get(i).remove());for(const i of list){const e=el("i","mark");e.dataset.x=i;e.contentEditable="false";keep.append(e)}}
  }
  // All blocks of one container, in the order of the page.
  sync(container,root,isLast){
    const list=[];
    for(const e of[...root.childNodes]){
      if(e.nodeType===3){if(e.data.trim())list.push(this.fresh(e));continue}
      if(e.dataset.k!==undefined)list.push(this.write(e));else if(e.dataset.x!==undefined)list.push(this.block(+e.dataset.x));
      else if(e.dataset.b!==undefined)list.push(this.kind.syncBlock(e));else if(e.tagName!=="BR")list.push(this.fresh(e))}
    this.kind.arrange(container,list,isLast)}
  block(x){const i=this.X[x];if(!i.live)i.live=i.xml.cloneNode(true);return i.live}
  fresh(e){const node=this.kind.empty(),k=this.add(this.K,{node,base:this.kind.base(node,{}),html:null,change:""});if(e.nodeType===1)e.dataset.k=k;this.used.add(k);this.fill(node,e,this.K[k]);return node}
  write(p){
    let k=+p.dataset.k,me=this.K[k];
    if(this.used.has(k)){const node=this.kind.twin(me.node);k=this.add(this.K,{node,base:me.base,html:null,change:me.change,num:me.num});me=this.K[k];p.dataset.k=k}
    this.used.add(k);const change=p.dataset.p||"";
    if(change!==me.change){this.kind.dressXml(me.node,JSON.parse(change||"{}"));me.change=change}
    if(p.innerHTML!==me.html){this.fill(me.node,p,me);me.html=p.innerHTML}return me.node}
  pieces(p,me){
    const list=[],emit=(kind,v,c)=>{const l=list[list.length-1];if(kind==="text"&&l&&l.kind==="text"&&l.r===c.r&&l.f===c.f&&l.w===c.w)l.v+=v;else list.push({kind,v,...c})};
    const visit=(n,c)=>{
      if(n.nodeType===3){const t=n.data.replace(/\u200b/g,"");if(t)emit("text",t,c);return}if(n.nodeType!==1)return;
      if(n.dataset.x!==undefined){emit("x",+n.dataset.x,{...c,w:n.dataset.w??null});return}if(n.tagName==="BR"){emit("text","\n",c);return}
      const d={...c};if(n.dataset.r!==undefined)d.r=+n.dataset.r,d.w=n.dataset.w??null,d.f=n.dataset.f||"";n.childNodes.forEach(x=>visit(x,d))};
    p.childNodes.forEach(n=>visit(n,{r:me.base,f:"",w:null}));
    // Browsers hold an empty last line open with one more break.
    const texts=list.filter(l=>l.kind==="text"),l=texts[texts.length-1];if(l&&l===list.filter(l=>!(l.kind==="x"&&this.X[l.v].group)).pop()&&l.v.endsWith("\n"))l.v=l.v.slice(0,-1);
    return list.filter(l=>l.kind!=="text"||l.v)}
  fill(node,p,me){
    this.kind.clear(node);const open=[];let into=node;
    const wrapTo=w=>{ // the chain of links and the like around this piece
      const chain=[];for(let i=w===null||w===undefined?null:+w;i!==null&&i!==undefined&&!isNaN(i);i=this.W[i].parent)chain.unshift(i);
      let same=0;while(same<open.length&&same<chain.length&&open[same].i===chain[same])same++;open.length=same;into=same?open[same-1].into:node;
      for(const i of chain.slice(same)){const shell=this.kind.shell(this.W[i].node);into.append(shell.node);into=shell.into;open.push({i,into})}};
    for(const l of this.pieces(p,me)){wrapTo(l.w);if(l.kind==="x")into.append(this.X[l.v].xml.cloneNode(true));else into.append(...this.kind.run(this.R[l.r].node,l.f?JSON.parse(l.f):{},l.v))}
    this.kind.close(node,me)}
  begin(){this.used=new Set()}
  // --- formatting
  selected(){
    const s=getSelection();let r=s.rangeCount&&this.rootOf(s.anchorNode)?s.getRangeAt(0):this.lastRange;if(!r||!this.rootOf(r.startContainer))return[];
    if(r.collapsed){const n=r.startContainer;if(n.nodeType!==3)return[];r=r.cloneRange();const t=n.data;let a=r.startOffset,b=a;while(a>0&&/\S/.test(t[a-1]))a--;while(b<t.length&&/\S/.test(t[b]))b++;r.setStart(n,a);r.setEnd(n,b)}
    const list=[],w=document.createTreeWalker(this.rootOf(r.startContainer),NodeFilter.SHOW_TEXT);
    for(let n;(n=w.nextNode());){if(!r.intersectsNode(n)||n.parentNode.closest("[data-x]")||!n.parentNode.closest("p"))continue;const a=n===r.startContainer?r.startOffset:0,b=n===r.endContainer?r.endOffset:n.length;if(b>a)list.push([n,a,b])}return list}
  lookAt(n){const s=n.parentNode.closest("[data-r]"),p=n.parentNode.closest("p"),r=s?+s.dataset.r:this.K[+(p.dataset.k||0)].base;return{...this.R[r].look,...JSON.parse(s&&s.dataset.f||"{}")}}
  format(change){
    const list=this.selected();if(!list.length)return;this.commit();const ends=[];
    for(const[n,a,b]of list){
      let s=n.parentNode.closest("[data-r]");if(!s){s=el("span");s.dataset.r=this.K[+n.parentNode.closest("p").dataset.k].base;n.replaceWith(s);s.append(n)}
      const t=n.data,cut=(x,y)=>{if(x===y)return null;const c=s.cloneNode(false);c.textContent=t.slice(x,y);return c},before=cut(0,a),mid=cut(a,b),after=cut(b,t.length);
      const others=[...s.childNodes],at=others.indexOf(n),front=at>0?s.cloneNode(false):null,rear=at<others.length-1?s.cloneNode(false):null;if(front)front.append(...others.slice(0,at));if(rear)rear.append(...others.slice(at+1));
      const f={...JSON.parse(s.dataset.f||"{}"),...change};mid.dataset.f=JSON.stringify(f);mid.style.cssText=this.kind.css({...this.R[+s.dataset.r].look,...f});
      s.replaceWith(...[front,before,mid,after,rear].filter(Boolean));ends.push(mid)}
    const r=document.createRange();r.setStart(ends[0].firstChild,0);const l=ends[ends.length-1].firstChild;r.setEnd(l,l.length);const s=getSelection();s.removeAllRanges();s.addRange(r);this.commit();this.drawBar()}
  toggle(key){const list=this.selected();if(list.length)this.format({[key]:!list.every(([n])=>this.lookAt(n)[key])})}
  resize(by){const list=this.selected();if(list.length)this.format({sz:Math.max(6,Math.round((this.lookAt(list[0][0]).sz||11)+by))})}
  paragraphs(){const s=getSelection(),r=s.rangeCount&&this.rootOf(s.anchorNode)?s.getRangeAt(0):this.lastRange;if(!r)return[];const root=this.rootOf(r.startContainer);return root?[...root.querySelectorAll("p[data-k]")].filter(p=>r.intersectsNode(p)):[]}
  setParagraphs(change){const list=this.paragraphs();if(!list.length)return;this.commit();for(const p of list){const f={...JSON.parse(p.dataset.p||"{}"),...change};p.dataset.p=JSON.stringify(f);this.kind.dress(p,this.K[+p.dataset.k],f)}this.commit();this.drawBar()}
  drawBar(){
    if(!F.change)return;const list=this.selected(),now=list.length?this.lookAt(list[0][0]):{},p=this.paragraphs()[0],pp=p?this.kind.state(p,this.K[+p.dataset.k]):{};
    const b=(k,d,t)=>tool(d,t,()=>this.toggle(k),!!now[k]),al=(v,d,t)=>tool(d,t,()=>this.setParagraphs({al:v}),pp.al===v);
    const left=$("bar").scrollLeft,sides=pp.rtl?[I.right,I.left]:[I.left,I.right];
    $("bar").replaceChildren(b("b",I.bold,T.bold),b("i",I.italic,T.italic),b("u",I.under,T.under),b("s",I.strike,T.strike),gap(),tool(I.smaller,T.smaller,()=>this.resize(-1)),el("span","note",now.sz?String(Math.round(now.sz*10)/10):""),tool(I.larger,T.larger,()=>this.resize(1)),
      tool(I.colour,T.colour,()=>pickColour(T.colour,COLOURS,c=>this.format({c}))),gap(),al("start",sides[0],T.start),al("center",I.centre,T.centre),al("end",sides[1],T.end),al("justify",I.justify,T.justify),tool(I.rtl,T.rtl,()=>this.setParagraphs({rtl:!pp.rtl}),!!pp.rtl),...this.kind.tools(p));$("bar").scrollLeft=left}
}

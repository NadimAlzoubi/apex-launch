const isArabic=document.documentElement.lang==="ar";
const T={en:{save:"Save",saved:"Saved",unsaved:"Not saved yet",saving:"Saving…",loading:"Opening…",undo:"Undo",redo:"Redo",more:"More",back:"Back",close:"Close",cancel:"Cancel",leaveAsk:"Save your changes?",discard:"Do not save",readOnly:"Only to read",
savedKept:"Saved. The version before is in the Recycle Bin of the computer",savedGone:"Saved. There is no copy of the version before",savedCopy:"Saved as a copy",nowLetters:n=>`Saved as ${n}, because the old letters of this file do not have everything you typed`,
conflict:"It was changed on the computer meanwhile",replaceIt:"Replace it with my version",asCopy:"Save mine as a copy",loadAgain:"Load it again, without my changes",again:"Try again",download:"Download",asText:"Show only the text",draft:"Changes that were not saved are still here. Go on with them?",goOn:"Go on",drop:"Discard them",
find:"Find",replace:"Replace",findHint:"Find…",replaceHint:"Replace with…",all:"All",next:"Next",prev:"Previous",cases:"Match case",replaced:n=>`Replaced: ${n}`,line:"Go to line",lineAsk:n=>`Line (1 – ${n})`,go:"Go",wrap:"Wrap long lines",numbers:"Line numbers",larger:"Larger",smaller:"Smaller",look:"Preview",words:"Text",table:"Table",format:"Tidy up JSON",badJson:"This JSON has a mistake",copyAll:"Copy everything",copied:"Copied",
lines:"Lines",letters:"Letters",
addRow:"Add a row below",delRow:"Delete this row",addCol:"Add a column after",delCol:"Delete this column",row:"Row",
tables:"Tables",views:"Views",structure:"Structure",sql:"SQL statement",exportAll:"Export everything as SQL",exportTable:"Export",csv:"CSV, for Excel",json:"JSON",sqlFile:"SQL statements",onlyFound:"Only the rows that were found",allRows:"All rows",rows:n=>n===1?"1 row":`${n.toLocaleString("en")} rows`,manyRows:"Many rows",view:"View",noTables:"There are no tables in it.",noRows:"No rows.",search:"Search in this table",newRow:"New row",delRowAsk:"Delete this row? The database as it was goes to the Recycle Bin of the computer first.",del:"Delete",noValue:"No value (NULL)",value:"Value",edit:"Edit",run:"Run",runHint:"SELECT * FROM …",ran:n=>`Done. Rows changed: ${n}`,cut:n=>`The first ${n} rows`,bytes:n=>`${n} of data`,saveBytes:"Save it on this phone",auto:"Automatic",key:"Key",required:"required",computed:"computed",sortUp:"Smallest first",sortDown:"Largest first",noSort:"In the order of the table",onlyHere:"Search only in this column",everywhere:"Search in all columns",pages:(a,b,c)=>c===null?`${a} – ${b}`:`${a} – ${b} of ${c}`,wholeValue:"Opening…",runNote:"Statements that change something work too, all of them or none.",runRead:"Only statements that read something work here.",
bold:"Bold",italic:"Italic",under:"Underline",strike:"Strikethrough",colour:"Text colour",fill:"Background",start:"Align to the start",centre:"Centre",end:"Align to the end",justify:"Justify",rtl:"Right to left",style:"Style",tableRow:"Table",newLine:"Add a row below",delLine:"Delete this row",picture:"Picture",drawing:"Drawing",chart:"Chart",formula:"Formula",object:"Object",note:"Note",notes:"Headers, footers and comments are not shown here. They stay as they are.",none:"None",
formulaLater:"Excel calculates this cell when it opens the file",headCell:"This is the heading of a table. Change it on the computer",arrayCell:"This cell belongs to a formula for several cells. Change it on the computer",notNow:"Sheets of this kind are shown only on the computer",cellHint:"Value or formula (=…)",slide:n=>`Slide ${n}`,hidden:"hidden",
locked:"This file is protected with a password, or it is no Office file",broken:"This file could not be read",old:"This browser is too old for Office files. Update it and try again",large:"Too large to open here",off:"No connection",gone:"It does not exist any more"},
ar:{save:"حفظ",saved:"محفوظ",unsaved:"لم يُحفظ بعد",saving:"جارٍ الحفظ…",loading:"جارٍ الفتح…",undo:"تراجع",redo:"إعادة",more:"المزيد",back:"رجوع",close:"إغلاق",cancel:"إلغاء",leaveAsk:"هل تريد حفظ تعديلاتك؟",discard:"عدم الحفظ",readOnly:"للقراءة فقط",
savedKept:"حُفظ. النسخة السابقة في سلة محذوفات الكمبيوتر",savedGone:"حُفظ. لا توجد نسخة مما كان قبل التعديل",savedCopy:"حُفظ كنسخة جديدة",nowLetters:n=>`حُفظ بترميز ${n}، لأن ترميز الملف القديم لا يشمل كل ما كتبته`,
conflict:"تغيّر الملف على الكمبيوتر أثناء التعديل",replaceIt:"استبداله بنسختي",asCopy:"حفظ نسختي كملف جديد",loadAgain:"فتحه من جديد دون تعديلاتي",again:"المحاولة من جديد",download:"تنزيل",asText:"عرض النص فقط",draft:"ما زالت هنا تعديلات لم تُحفظ. هل تتابع بها؟",goOn:"متابعة",drop:"تجاهلها",
find:"بحث",replace:"استبدال",findHint:"ابحث عن…",replaceHint:"استبدله بـ…",all:"الكل",next:"التالي",prev:"السابق",cases:"مطابقة حالة الأحرف",replaced:n=>`استُبدل: ${n}`,line:"الانتقال إلى سطر",lineAsk:n=>`رقم السطر (1 – ${n})`,go:"انتقال",wrap:"التفاف الأسطر الطويلة",numbers:"أرقام الأسطر",larger:"تكبير",smaller:"تصغير",look:"معاينة",words:"النص",table:"جدول",format:"ترتيب JSON",badJson:"في ملف JSON هذا خطأ",copyAll:"نسخ الكل",copied:"نُسخ",
lines:"الأسطر",letters:"الترميز",
addRow:"إضافة صف تحته",delRow:"حذف هذا الصف",addCol:"إضافة عمود بعده",delCol:"حذف هذا العمود",row:"صف",
tables:"الجداول",views:"طرق العرض",structure:"البنية",sql:"أمر SQL",exportAll:"تصدير الكل بصيغة SQL",exportTable:"تصدير",csv:"ملف CSV لبرنامج Excel",json:"JSON",sqlFile:"أوامر SQL",onlyFound:"الصفوف التي وجدها البحث فقط",allRows:"كل الصفوف",rows:n=>`الصفوف: ${n.toLocaleString("en")}`,manyRows:"صفوف كثيرة",view:"عرض",noTables:"لا توجد فيها جداول.",noRows:"لا توجد صفوف.",search:"ابحث في هذا الجدول",newRow:"صف جديد",delRowAsk:"حذف هذا الصف؟ تُحفظ نسخة من قاعدة البيانات في سلة محذوفات الكمبيوتر أولًا.",del:"حذف",noValue:"بلا قيمة (NULL)",value:"القيمة",edit:"تعديل",run:"تنفيذ",runHint:"SELECT * FROM …",ran:n=>`تم. الصفوف التي تغيرت: ${n}`,cut:n=>`أول ${n} صف`,bytes:n=>`بيانات بحجم ${n}`,saveBytes:"حفظها على هذا الهاتف",auto:"تلقائي",key:"مفتاح",required:"مطلوب",computed:"محسوب",sortUp:"الأصغر أولًا",sortDown:"الأكبر أولًا",noSort:"بترتيب الجدول",onlyHere:"البحث في هذا العمود فقط",everywhere:"البحث في كل الأعمدة",pages:(a,b,c)=>c===null?`${a} – ${b}`:`${a} – ${b} من ${c}`,wholeValue:"جارٍ الفتح…",runNote:"تعمل أيضًا الأوامر التي تغيّر البيانات، فإما أن تنجح كلها أو لا يُنفَّذ شيء منها.",runRead:"تعمل هنا أوامر القراءة فقط.",
bold:"غامق",italic:"مائل",under:"تحته خط",strike:"يتوسطه خط",colour:"لون النص",fill:"لون الخلفية",start:"محاذاة إلى البداية",centre:"توسيط",end:"محاذاة إلى النهاية",justify:"ضبط",rtl:"من اليمين إلى اليسار",style:"النمط",tableRow:"الجدول",newLine:"إضافة صف تحته",delLine:"حذف هذا الصف",picture:"صورة",drawing:"رسم",chart:"مخطط",formula:"معادلة",object:"عنصر",note:"حاشية",notes:"لا تظهر هنا رؤوس الصفحات وتذييلاتها والتعليقات، وتبقى في الملف كما هي.",none:"بلا",
formulaLater:"يحسب Excel هذه الخلية عند فتح الملف",headCell:"هذا عنوان عمود في جدول، فعدّله من الكمبيوتر",arrayCell:"هذه الخلية جزء من معادلة لعدة خلايا، فعدّلها من الكمبيوتر",notNow:"هذا النوع من الأوراق يُعرض على الكمبيوتر فقط",cellHint:"قيمة أو معادلة (=…)",slide:n=>`الشريحة ${n}`,hidden:"مخفية",
locked:"الملف محمي بكلمة مرور، أو أنه ليس ملف Office",broken:"تعذرت قراءة هذا الملف",old:"هذا المتصفح قديم ولا يستطيع فتح ملفات Office. حدّثه ثم حاول من جديد",large:"الملف أكبر من أن يُفتح هنا",off:"لا يوجد اتصال",gone:"لم يعد موجودًا",
why:{"It does not exist any more":"لم يعد موجودًا","Windows does not allow this":"لا يسمح Windows بذلك","Another program is using it":"يستخدمه برنامج آخر على الكمبيوتر الآن","Not enough room on this drive":"لا توجد مساحة كافية على هذا القرص","This is not changed from the phone":"لا يمكن تغييره من الهاتف","Changing files is switched off on the computer":"تغيير الملفات متوقف من الكمبيوتر","Too large to change here":"الملف أكبر من أن يُعدَّل هنا","Too large":"أكبر من المسموح","This is not a text file":"هذا ليس ملفًا نصيًا","This is not a whole Office file":"ملف Office هذا غير مكتمل","It was changed on the computer meanwhile":"تغيّر الملف على الكمبيوتر أثناء التعديل","There is no text in this file":"لا يوجد نص في هذا الملف","This is no SQLite database, or it is encrypted":"هذه ليست قاعدة بيانات SQLite، أو أنها مشفّرة","Another program is using this database":"يستخدم برنامج آخر قاعدة البيانات هذه الآن","This database can only be read":"قاعدة البيانات هذه للقراءة فقط","This database is damaged":"قاعدة البيانات هذه تالفة","Stopped, because it took too long":"أُوقف لأنه استغرق وقتًا طويلًا","This statement is not allowed here":"هذا الأمر غير مسموح هنا","This row does not exist any more":"لم يعد هذا الصف موجودًا","This value is computed from others":"هذه القيمة محسوبة من قيم أخرى","Type a statement first":"اكتب أمرًا أولًا","A transaction was left open, so nothing was changed":"بقيت معاملة مفتوحة، فلم يتغير شيء","There is nothing in it":"لا يوجد شيء فيها","Closed on the computer":"أُغلق الاتصال من الكمبيوتر","Interrupted":"انقطع الاتصال"}}}[isArabic?"ar":"en"];
const $=id=>document.getElementById(id);
const label=(e,text)=>{e.setAttribute("aria-label",text);e.title=text;return e};
const el=(tag,cls,...inside)=>{const e=document.createElement(tag);if(cls)e.className=cls;e.append(...inside.filter(i=>i!==undefined&&i!==null));return e};
const icon=d=>{const n="http://www.w3.org/2000/svg",s=document.createElementNS(n,"svg"),p=document.createElementNS(n,"path");s.setAttribute("viewBox","0 0 24 24");s.setAttribute("aria-hidden","true");p.setAttribute("d",d);s.append(p);return s};
const ltr=text=>{const b=el("bdi","",text);b.dir="ltr";return b};
const size=n=>{const u=["B","KB","MB","GB"];let i=0;while(n>=1000&&i<3){n/=1024;i++}return (i&&n<100?n.toFixed(1):Math.round(n))+" "+u[i]};
const I={back:"M15 5l-7 7 7 7",forth:"M9 5l7 7-7 7",undo:"M9 14L4 9l5-5M4 9h10a6 6 0 0 1 0 12h-3",redo:"M15 14l5-5-5-5M20 9H10a6 6 0 0 0 0 12h3",more:"M12 5h.01M12 12h.01M12 19h.01",cross:"M6 6l12 12M18 6L6 18",tick:"M5 12l5 5 9-10",find:"M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM16 16l4.5 4.5",up:"M12 19V5M6 11l6-6 6 6",down:"M12 5v14M6 13l6 6 6-6",save:"M12 4v11M7 11l5 5 5-5M5 20h14",look:"M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z",words:"M5 5h14M5 10h14M5 15h9M5 20h6",table:"M4 5h16v14H4zM4 10h16M4 15h16M10 5v14",wrap:"M4 6h16M4 12h13a3 3 0 0 1 0 6h-4M15 15l-3 3 3 3M4 18h4",numbers:"M10 6h10M10 12h10M10 18h10M4 5l1-1v4M4 11h2l-2 3h2M4 17h2v3H4",line:"M4 12h12M12 7l5 5-5 5M20 5v14",larger:"M12 5v14M5 12h14",smaller:"M5 12h14",format:"M9 4H7a2 2 0 0 0-2 2v4l-2 2 2 2v4a2 2 0 0 0 2 2h2M15 4h2a2 2 0 0 1 2 2v4l2 2-2 2v4a2 2 0 0 1-2 2h-2",copy:"M9 9h11v11H9zM5 15H4V4h11v1",add:"M12 5v14M5 12h14",del:"M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5",again:"M20 12a8 8 0 1 1-2.5-5.8M20 3v4h-4",edit:"M4 20l1-4L16 5l3 3L8 19zM14 7l3 3",run:"M8 5l11 7-11 7z",info:"M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM12 11v5M12 8h.01",cases:"M3 18l4-12 4 12M4.5 14h5M17 11a3 3 0 1 0 0 7 3 3 0 0 0 0-7zM20 11v7",
bold:"M7 5h6a3.5 3.5 0 0 1 0 7H7zM7 12h7a3.5 3.5 0 0 1 0 7H7z",italic:"M10 5h7M7 19h7M14 5l-4 14",under:"M7 4v7a5 5 0 0 0 10 0V4M5 20h14",strike:"M4 12h16M16 7c-1-2-3-2.5-4.5-2.5C9 4.500 7.500 6 7.500 8c0 1 .5 2 1.500 2.500M8 17c1 2 3 2.500 4.500 2.500 2.500 0 4-1.500 4-3.500 0-.7-.2-1.400-.6-2",colour:"M6 16L12 4l6 12M8.500 11.500h7M4 20h16",fill:"M5 11l7-7 7 7-7 7zM19 15s2 2.500 2 4a2 2 0 0 1-4 0c0-1.500 2-4 2-4z",left:"M4 6h16M4 11h10M4 16h16M4 21h10",centre:"M4 6h16M7 11h10M4 16h16M7 21h10",right:"M4 6h16M10 11h10M4 16h16M10 21h10",justify:"M4 6h16M4 11h16M4 16h16M4 21h16",rtl:"M10 4h8M13 4v11M17 4v11M13 9a2.500 2.500 0 0 1 0-5M4 19h14M7 16l-3 3 3 3",style:"M5 5h14M12 5v14M9 19h6",sort:"M7 4v15M4 16l3 3 3-3M13 6h7M13 11h5M13 16h3"};
const store={get(k,d){try{return JSON.parse(localStorage.getItem(k))??d}catch{return d}},set(k,v){try{localStorage.setItem(k,JSON.stringify(v))}catch{}}};
const said=text=>{const w=T.why;if(!w)return text;if(w[text])return w[text];const at=text.indexOf(": ");return at>0&&w[text.slice(0,at)]?w[text.slice(0,at)]+": "+text.slice(at+2):text};
class Refused extends Error{constructor(why){super(said(why));this.why=why}}
async function ask(path,options){
  // What only reads is tried again: Wi-Fi is gone for a moment now and then.
  let r=null;for(let left=options&&options.method==="POST"?1:3;!r;)try{r=await fetch(path,{cache:"no-store",...options})}catch{if(!--left)throw new Refused(T.off);await new Promise(ok=>setTimeout(ok,500))}
  if(!r.ok)throw new Refused(r.status===404?"It does not exist any more":await r.text());
  return r;
}
const api=async(path,options)=>(await ask(path,options)).json();
const post=(path,body="")=>api(path,{method:"POST",body});
const at=(what,more={})=>`${what}/${F.id}?`+Object.entries(more).filter(([,v])=>v!==undefined&&v!==null).map(([k,v])=>k+"="+encodeURIComponent(v)).join("&");
let toastTimer=0;
function toast(text){$("toast").textContent=text;$("toast").hidden=false;clearTimeout(toastTimer);toastTimer=setTimeout(()=>$("toast").hidden=true,4000)}
const tries=async work=>{try{return await work()}catch(x){if(!(x instanceof Refused))console.error(x);toast(x.message)}};
function copyText(text){const t=el("textarea");t.value=text;t.readOnly=true;t.style.cssText="position:fixed;top:0;opacity:0";document.body.append(t);t.select();t.setSelectionRange(0,text.length);const ok=document.execCommand("copy");t.remove();return ok}
{{save}}
// --- the back button: what lies on top closes first, and nothing that is not
// saved goes without being asked.
const layers=[];let landed=null,isGuarded=false;
const depth=()=>(history.state&&history.state.depth)||0;
const push=()=>history.pushState({depth:depth()+1},"");
addEventListener("popstate",()=>{
  if(layers.length)layers.pop()();
  else if(isGuarded){isGuarded=false;if(F.dirty){guard();askToLeave();return}leave();return}
  if(landed){const l=landed;landed=null;l()}
});
addEventListener("keydown",e=>{if(e.key==="Escape"&&layers.length)history.back()});
function guard(){if(!isGuarded){isGuarded=true;push()}}
const back=()=>new Promise(ok=>{landed=ok;history.back()});
function layer(close){layers.push(close);push()}
function leave(){F.dirty=false;const n=depth()+1;isGuarded=false;const late=setTimeout(()=>location.replace("./"),history.length>n?3000:0);addEventListener("pagehide",()=>clearTimeout(late),{once:true});if(history.length>n)history.go(-n)}
function askToLeave(){menu(T.leaveAsk,"",[act(I.save,T.save,async()=>{if(await save())leave()}),act(I.del,T.discard,()=>{dropDraft();leave()},"bad"),act(I.cross,T.cancel,()=>{})])}
addEventListener("beforeunload",e=>{if(F.dirty)e.preventDefault()});
function sheet(build,onClose){
  const s=$("sheet");$("toast").hidden=true;s.replaceChildren();build(s);$("veil").hidden=false;s.scrollTop=0;
  layer(()=>{$("veil").hidden=true;s.replaceChildren();if(onClose)onClose()});
}
$("veil").onclick=e=>{if(e.target===$("veil"))history.back()};
const act=(d,text,run,cls)=>{const b=el("button",cls||"",icon(d),el("span","",text));b.onclick=async()=>{await back();run()};return b};
function menu(title,note,acts){sheet(s=>{if(title)s.append(el("h3","",title));if(note)s.append(el("p","note",note));s.append(el("div","acts",...acts.filter(Boolean)))})}
function question(title,value,go,run,more={}){
  sheet(s=>{
    const f=el("input");f.type="text";f.value=value;f.autocomplete="off";f.setAttribute("aria-label",title);f.dir="auto";Object.assign(f,more);
    const ok=el("button","big",go),no=el("button","big second",T.cancel),done=async()=>{const v=f.value.trim();if(!v)return;await back();run(v)};
    ok.onclick=done;no.onclick=()=>history.back();f.onkeydown=e=>{if(e.key==="Enter")done()};
    s.append(el("h3","",title),f,el("div","pair",no,ok));setTimeout(()=>{f.focus();f.select()},30);
  });
}
const tool=(d,text,run,isOn)=>{const b=label(el("button","sq",icon(d)),text);b.onpointerdown=e=>e.preventDefault();b.onclick=run;if(isOn!==undefined)b.setAttribute("aria-pressed",isOn);return b};
const gap=()=>el("i","gap");
// The keyboard covers the page on an iPhone instead of making it smaller.
const fitHeight=()=>{const v=visualViewport;document.body.style.setProperty("--high",v.height+"px");document.body.style.top=v.offsetTop+"px";document.body.style.bottom="auto"};
if(window.visualViewport){visualViewport.onresize=visualViewport.onscroll=fitHeight}

// --- the file
const F={id:0,name:"",view:"",version:"",change:false,dirty:false,edits:0,letters:""};
let M=null;
function head(){
  $("title").textContent=F.name;document.title=F.name;
  $("state").textContent=F.saving?T.saving:!F.change?T.readOnly:F.dirty?T.unsaved:M&&M.isLive?"":F.wasSaved?T.saved:"";
  const may=F.change&&M&&!M.isLive;$("save").hidden=$("undo").hidden=$("redo").hidden=!may;
  $("save").disabled=!F.dirty||F.saving;$("undo").disabled=!(M&&M.canUndo&&M.canUndo());$("redo").disabled=!(M&&M.canRedo&&M.canRedo());
}
function edited(){F.edits++;if(!F.dirty){F.dirty=true;guard()}head()}
async function save(how={}){
  if(F.saving||!M||!M.pack)return false;
  F.saving=true;head();
  try{
    // What was still being typed is taken first, and only then counted.
    const packing=M.pack(),stamp=F.edits,body=await packing;
    const r=await post(at(M.isText?"write":"save",{version:how.any?"any":F.version,copy:how.copy?1:undefined}),body);
    F.version=r.version;F.wasSaved=true;if(F.edits===stamp){F.dirty=false;dropDraft()}
    if(how.copy){F.id=r.id;F.name=r.name;remember()}
    const isOther=F.letters&&r.letters&&r.letters!==F.letters;if(r.letters)F.letters=r.letters;
    toast(isOther?T.nowLetters(r.letters):how.copy?T.savedCopy:r.kept?T.savedKept:T.savedGone);
    return true;
  }catch(x){
    if(!(x instanceof Refused))console.error(x);
    const copy=act(I.copy,T.asCopy,()=>save({copy:true}));
    if(x.why==="It was changed on the computer meanwhile")menu(x.message,"",[act(I.save,T.replaceIt,()=>save({any:true})),copy,act(I.again,T.loadAgain,()=>{F.dirty=false;dropDraft();location.reload()},"bad")]);
    else if(x.why)menu(x.message,"",[act(I.again,T.again,()=>save(how)),!how.copy&&copy,act(I.cross,T.cancel,()=>{})]);
    else toast(T.broken);
    return false;
  }finally{F.saving=false;head()}
}
const remember=()=>history.replaceState(history.state,"","#"+new URLSearchParams({id:F.id,name:F.name,view:F.view}));
const draftKey=()=>"draft|"+F.name+"|"+F.version;
function dropDraft(){try{Object.keys(sessionStorage).filter(k=>k.startsWith("draft|"+F.name+"|")).forEach(k=>sessionStorage.removeItem(k))}catch{}}
function fail(why,more=[]){
  const b=(name,run,cls)=>{const e=el("button","big "+(cls||""),name);e.onclick=run;return e};
  $("bar").replaceChildren();$("foot").replaceChildren();F.change=false;M=null;head();$("state").textContent="";
  $("work").replaceChildren(el("div","tell",el("p","",why),...more.map(([n,r])=>b(n,r)),b(T.download,()=>download("found/"+F.id+"/"+encodeURIComponent(F.name),F.name),"second")));
}
const asText=()=>{F.view="words";remember();begin()};
label($("leave"),T.back).append(icon(isArabic?I.forth:I.back));label($("undo"),T.undo).append(icon(I.undo));label($("redo"),T.redo).append(icon(I.redo));label($("more"),T.more).append(icon(I.more));$("save").textContent=T.save;
for(const b of["undo","redo","save","more"])$(b).onpointerdown=e=>e.preventDefault();
$("leave").onclick=()=>F.dirty?askToLeave():leave();$("save").onclick=()=>save();
$("undo").onclick=()=>{M.undo();head()};$("redo").onclick=()=>{M.redo();head()};
$("more").onclick=()=>menu(F.name,M&&M.about?M.about():"",[...(M&&M.menu?M.menu():[]),act(I.save,T.download,()=>download("found/"+F.id+"/"+encodeURIComponent(F.name),F.name))]);
addEventListener("keydown",e=>{
  if(!(e.ctrlKey||e.metaKey)||e.altKey)return;const k=e.key.toLowerCase();
  if(k==="s"){e.preventDefault();if(F.dirty)save()}
  else if(M&&M.undo&&(k==="z"||k==="y")&&!$("veil").contains(e.target)&&!$("panel").contains(e.target)){e.preventDefault();if(k==="y"||e.shiftKey)M.canRedo()&&M.redo();else M.canUndo()&&M.undo();head()}
  else if(k==="f"&&M&&M.find){e.preventDefault();M.find()}
});
async function begin(){
  const q=new URLSearchParams(location.hash.slice(1));F.id=+q.get("id");F.name=q.get("name")||"";F.view=q.get("view")||"edit";
  $("work").replaceChildren(el("p","tell note",T.loading));head();
  try{
    if(F.view==="data"){M=Data;await Data.open()}
    else if(F.view==="word"||F.view==="sheet"||F.view==="slides"){
      if(!window.DecompressionStream)return fail(T.old,[[T.asText,asText]]);
      const f=await api(at("facts"));F.version=f.version;F.change=f.change;
      const data=new Uint8Array(await(await ask("found/"+F.id)).arrayBuffer());
      const m={word:Word,sheet:Sheets,slides:Slides}[F.view];await m.open(data);M=m;
    }else if(F.view==="words"){const t=await api("words/"+F.id);F.change=false;M=Text;Text.open(t.text+(t.cut?"\n…":""))}
    else{const t=await api("plain/"+F.id);F.version=t.version;F.change=t.change;F.letters=t.letters;M=Text;Text.open(t.text)}
    head();
  }catch(x){
    if(!(x instanceof Refused))console.error(x);
    fail(x.message===undefined||!(x instanceof Refused)?T.broken:x.message,F.view!=="data"&&F.view!=="words"?[[T.asText,asText]]:[]);
  }
}

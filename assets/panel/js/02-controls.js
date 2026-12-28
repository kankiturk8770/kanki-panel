// ==================================================================== the controls every page uses
// One of each: the choice list (k-select), the row of tabs (k-tabs), the save bar, a window with its head and foot, a
// question, a state and a technical value. No page makes its own, and none uses the browser's own list, question or prompt.

// ---------------------------------------------------------------- the choice list
// <k-select> holds <option>s (and <optgroup>s) as the browser's own list does, with the same value, options,
// selectedIndex, disabled and «change»; it opens as a list under it, on a phone as a sheet from the bottom. A long list
// can be searched. An option may carry data-cc (a country's flag) and data-sub (a second line).
(function(){
'use strict';
var OPEN=null,LONG=8;
var FACE='<style>:host{display:inline-flex;min-width:0;cursor:pointer;vertical-align:middle}:host([hidden]){display:none}:host([disabled]){cursor:not-allowed;opacity:.55}'+
 'button{all:unset;box-sizing:border-box;flex:1 1 auto;min-width:0;display:flex;align-items:center;gap:8px;padding:0 12px;cursor:inherit;font:inherit;color:inherit;border-radius:inherit}'+
 '.v{flex:1 1 auto;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;text-align:start}.v.no{opacity:.6}i{flex:none;font-style:normal}i:empty{display:none}'+
 'svg{flex:none;width:16px;height:16px;opacity:.65;transition:transform .16s}button[aria-expanded=true] svg{transform:rotate(180deg)}</style>'+
 '<button type="button" aria-haspopup="listbox" aria-expanded="false"><i></i><span class="v"></span><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 9l6 6 6-6"/></svg></button>';
class KSelect extends HTMLElement{
 static get formAssociated(){return true}
 static get observedAttributes(){return ['disabled','aria-label']}
 constructor(){super();var me=this,r=this.attachShadow({mode:'open',delegatesFocus:true});r.innerHTML=FACE;
  this._in=this.attachInternals?this.attachInternals():null;this._none=false;this._b=r.querySelector('button');
  this._b.addEventListener('click',function(){if(OPEN&&OPEN.el===me)shut(true);else show(me)});
  this._b.addEventListener('keydown',function(e){if(e.key=='ArrowDown'||e.key=='ArrowUp'){e.preventDefault();show(me)}});
  this._mo=new MutationObserver(function(l){if(l.some(function(x){return x.type=='childList'}))me._none=false;me.draw()})}
 connectedCallback(){this._mo.observe(this,{childList:true,subtree:true,characterData:true,attributes:true,attributeFilter:['selected','label','value','disabled']});this.draw()}
 disconnectedCallback(){this._mo.disconnect();if(OPEN&&OPEN.el===this)shut(false)}
 attributeChangedCallback(){this.draw()}
 formDisabledCallback(){this.draw()}
 get options(){return Array.prototype.slice.call(this.querySelectorAll('option'))}
 _cur(){var l=this.options,i;if(this._none)return null;for(i=l.length-1;i>=0;i--)if(l[i].selected)return l[i];for(i=0;i<l.length;i++)if(!l[i].disabled)return l[i];return l[0]||null}
 _pick(o){this.options.forEach(function(x){x.selected=x===o});this._none=!o;this.draw()}
 get value(){var o=this._cur();return o?o.value:''}
 set value(v){v=String(v==null?'':v);this._pick(this.options.filter(function(o){return o.value===v})[0]||null)}
 get selectedIndex(){return this.options.indexOf(this._cur())}
 set selectedIndex(i){this._pick(this.options[i]||null)}
 get disabled(){return this.hasAttribute('disabled')}
 set disabled(v){this.toggleAttribute('disabled',!!v)}
 // what it is called: its own name, its label, or the label written just before it
 get called(){var l=this._in&&this._in.labels&&this._in.labels[0],p=this.previousElementSibling;return this.getAttribute('aria-label')||(l&&l.textContent.trim())||(p&&p.nodeName=='LABEL'?p.textContent.trim():'')}
 draw(){var o=this._cur(),v=this._b.querySelector('.v'),f=this._b.querySelector('i');
  v.textContent=o?o.label||o.textContent.trim():t('Choose…');v.className='v'+(o?'':' no');f.textContent='';if(o&&o.dataset.cc)f.insertAdjacentHTML('beforeend',flagOf(o.dataset.cc));
  this._b.disabled=this.disabled;this._b.setAttribute('aria-label',(this.called?this.called+': ':'')+v.textContent);if(this._in&&this._in.setFormValue)this._in.setFormValue(this.value)}
 choose(o){if(o&&!o.disabled&&o!==this._cur()){this._pick(o);this.dispatchEvent(new Event('input',{bubbles:true}));this.dispatchEvent(new Event('change',{bubbles:true}))}}}
customElements.define('k-select',KSelect);

function rows(el,q){var cur=el._cur(),out='',grp=null;q=q.trim().toLowerCase();
 el.options.forEach(function(o,i){var tx=o.label||o.textContent.trim(),sub=o.dataset.sub||'';if(o.hidden||q&&(tx+' '+sub+' '+o.value).toLowerCase().indexOf(q)<0)return;
  var g=o.parentNode.nodeName=='OPTGROUP'?o.parentNode.label:'';if(g!==grp){grp=g;if(g)out+='<div class="kp-g">'+esc(g)+'</div>'}
  out+='<button type="button" class="kp-o'+(o===cur?' on':'')+'" role="option" id="kp_'+i+'" data-i="'+i+'" tabindex="-1" aria-selected="'+(o===cur)+'"'+(o.disabled?' disabled':'')+'>'+(o.dataset.cc?flagOf(o.dataset.cc):'')+'<span><bdi>'+esc(tx)+'</bdi>'+(sub?'<small>'+esc(sub)+'</small>':'')+'</span>'+ic('check',16)+'</button>'});
 return out||'<p class="muted kp-n">'+t('Nothing found')+'</p>'}
// a list over everything: under its button, on a phone a sheet from the bottom. The choice list and the menu of rarer actions are both this
function open(el,btn,name,top,list,pick){shut(false);var sheet=matchMedia('(max-width:640px)').matches,w=document.createElement('div');w.id='kpick';w.className=sheet?'sheet':'pop';
 w.innerHTML='<div class="kp-b" role="dialog" aria-label="'+esc(name)+'">'+(sheet?'<div class="kp-h"><b dir="auto">'+esc(name)+'</b><button type="button" class="ib" data-x aria-label="'+esc(t('Close'))+'">'+ic('close',17)+'</button></div>':'')+top+list+'</div>';
 document.body.appendChild(w);OPEN={el:el,btn:btn,w:w};btn.setAttribute('aria-expanded','true');if(!sheet)place(btn,w.firstChild);
 w.addEventListener('click',function(e){var b=e.target.closest('.kp-o');if(b&&!b.disabled){shut(true);pick(b)}else if(e.target===w||e.target.closest('[data-x]'))shut(true)});return w}
function show(el){if(el.disabled||!el.options.length)return shut(false);
 var w=open(el,el._b,el.called||t('Choose…'),el.options.length>LONG?'<label class="kp-q">'+ic('search',16)+'<input type="search" autocomplete="off" placeholder="'+esc(t('Search'))+'" aria-label="'+esc(t('Search'))+'"></label>':'','<div class="kp-l" role="listbox" tabindex="0">'+rows(el,'')+'</div>',function(b){el.choose(el.options[+b.dataset.i])}),
  list=w.querySelector('.kp-l'),q=w.querySelector('input'),c=list.querySelector('.on')||list.querySelector('.kp-o');
 if(c){mark(c);list.scrollTop=c.offsetTop-list.clientHeight/2}
 (q&&!matchMedia('(pointer:coarse)').matches?q:list).focus({preventScroll:true});
 if(q)q.oninput=function(){list.innerHTML=rows(el,this.value);mark(list.querySelector('.kp-o'))}}
// the rarer actions of one thing, from its «⋯» button: [[label, function, 'danger' | 'warn' | '', icon]]; the dangerous ones come last, apart
window.kMenu=function(btn,name,items){if(OPEN&&OPEN.btn===btn)return shut(true);var bad=function(x){return x[2]=='danger'},l=items.filter(function(x){return !bad(x)}).concat(items.filter(bad)),n=l.length-items.filter(bad).length;
 var w=open(btn,btn,name||t('More'),'','<div class="kp-l" role="menu" tabindex="0">'+l.map(function(x,i){return (i&&i==n?'<div class="kp-s"></div>':'')+'<button type="button" class="kp-o'+(x[2]?' '+x[2]:'')+'" role="menuitem" id="kp_'+i+'" data-i="'+i+'" tabindex="-1">'+(x[3]?ic(x[3],18):'')+'<span>'+x[0]+'</span></button>'}).join('')+'</div>',function(b){l[+b.dataset.i][1]()});
 w.querySelector('.kp-l').focus({preventScroll:true})};
// under the field, or above it where there is more room; always inside the screen
function place(el,b){var r=el.getBoundingClientRect(),W=innerWidth,H=innerHeight,wd=Math.min(W-16,Math.max(r.width,220)),under=H-r.bottom-12,over=r.top-12,up=under<Math.min(b.scrollHeight,280)&&over>under,rtl=document.documentElement.dir=='rtl';
 b.style.width=wd+'px';b.style.maxHeight=Math.min(380,up?over:under)+'px';b.style.left=Math.max(8,Math.min(W-wd-8,rtl?r.right-wd:r.left))+'px';if(up)b.style.bottom=(H-r.top+4)+'px';else b.style.top=(r.bottom+4)+'px'}
function mark(o){if(!OPEN)return;var l=OPEN.w.querySelector('.kp-l');Array.prototype.forEach.call(l.querySelectorAll('.cur'),function(x){x.classList.remove('cur')});if(!o)return;o.classList.add('cur');l.setAttribute('aria-activedescendant',o.id);
 if(o.offsetTop<l.scrollTop)l.scrollTop=o.offsetTop-6;else if(o.offsetTop+o.offsetHeight>l.scrollTop+l.clientHeight)l.scrollTop=o.offsetTop+o.offsetHeight-l.clientHeight+6}
function shut(back){if(!OPEN)return;var o=OPEN;OPEN=null;o.w.remove();o.btn.setAttribute('aria-expanded','false');if(back&&o.el.isConnected)o.el.focus({preventScroll:true})}
window.kPickOpen=function(){return !!OPEN};
// while a list is open its keys are its own: Escape closes the list, not the window under it
document.addEventListener('keydown',function(e){if(!OPEN)return;var k=e.key,l=Array.prototype.slice.call(OPEN.w.querySelectorAll('.kp-o:not([disabled])')),i=l.findIndex(function(x){return x.classList.contains('cur')});
 e.stopPropagation();
 if(k=='Escape'||k=='Tab'){e.preventDefault();shut(true)}
 else if(k=='Enter'||k==' '&&e.target.nodeName!='INPUT'){e.preventDefault();if(l[i])l[i].click()}
 else if(k=='ArrowDown'||k=='ArrowUp'){e.preventDefault();mark(l[i<0?0:Math.max(0,Math.min(l.length-1,i+(k=='ArrowDown'?1:-1)))])}
 else if((k=='Home'||k=='End')&&e.target.nodeName!='INPUT'){e.preventDefault();mark(l[k=='Home'?0:l.length-1])}
 else if(k.length==1&&e.target.nodeName!='INPUT'){var n=l.concat(l).slice(i+1).filter(function(x){return x.textContent.trim().toLowerCase().indexOf(k.toLowerCase())==0})[0];if(n)mark(n)}},true);
addEventListener('resize',function(){if(OPEN&&OPEN.w.className=='pop')shut(false)});
document.addEventListener('scroll',function(e){if(OPEN&&OPEN.w.className=='pop'&&!OPEN.w.contains(e.target))shut(false)},true);

// ---------------------------------------------------------------- a row of tabs
// <k-tabs> scrolls inside itself, fades at the side that has more, and keeps the open one (.on) in sight.
class KTabs extends HTMLElement{
 constructor(){super();var me=this,r=this.attachShadow({mode:'open'});
  r.innerHTML='<style>:host{display:block;min-width:0;max-width:100%}:host([hidden]){display:none}.r{--f:26px;position:relative;display:flex;flex-direction:var(--tabs-dir,row);gap:var(--tabs-gap,4px);overflow-x:auto;overflow-y:hidden;scrollbar-width:none;overscroll-behavior-x:contain;-webkit-overflow-scrolling:touch}.r::-webkit-scrollbar{display:none}'+
   '.r.a{-webkit-mask-image:linear-gradient(to right,transparent,#000 var(--f));mask-image:linear-gradient(to right,transparent,#000 var(--f))}.r.b{-webkit-mask-image:linear-gradient(to left,transparent,#000 var(--f));mask-image:linear-gradient(to left,transparent,#000 var(--f))}'+
   '.r.a.b{-webkit-mask-image:linear-gradient(to right,transparent,#000 var(--f),#000 calc(100% - var(--f)),transparent);mask-image:linear-gradient(to right,transparent,#000 var(--f),#000 calc(100% - var(--f)),transparent)}</style><div class="r"><slot></slot></div>';
  this._r=r.querySelector('.r');this._r.addEventListener('scroll',function(){me.edges()},{passive:true});
  // the arrow keys go from tab to tab
  this.addEventListener('keydown',function(e){var l=Array.prototype.slice.call(me.children),i=l.indexOf(e.target.closest('k-tabs>*')),k=e.key,d=getComputedStyle(me).direction=='rtl'?-1:1,n=k=='ArrowRight'?i+d:k=='ArrowLeft'?i-d:k=='Home'?0:k=='End'?l.length-1:-1;
   if(i<0||n<0||n>=l.length)return;e.preventDefault();l[n].focus()});
  this._ro=new ResizeObserver(function(){me.show(false)});this._mo=new MutationObserver(function(){me.show(me._on)})}
 connectedCallback(){this._on=false;this._ro.observe(this);this._mo.observe(this,{childList:true,subtree:true,attributes:true,attributeFilter:['class','hidden','style']});this.show(false)}
 disconnectedCallback(){this._ro.disconnect();this._mo.disconnect()}
 edges(){var r=this._r,max=r.scrollWidth-r.clientWidth,x=r.scrollLeft,rtl=getComputedStyle(r).direction=='rtl';
  r.classList.toggle('a',rtl?-x<max-2:x>2);r.classList.toggle('b',rtl?-x>2:x<max-2)}
 show(soft){var a=this.querySelector('.on'),r=this._r;if(a&&r.scrollWidth>r.clientWidth+1){var o=r.getBoundingClientRect(),b=a.getBoundingClientRect();
   if(b.left<o.left+30||b.right>o.right-30)r.scrollBy({left:(b.left+b.width/2)-(o.left+o.width/2),behavior:soft&&!matchMedia('(prefers-reduced-motion:reduce)').matches?'smooth':'auto'})}
  if(a)this._on=true;this.edges()}}
customElements.define('k-tabs',KTabs);

// ---------------------------------------------------------------- numbers typed in Persian
// a field of a number (inputmode) or an hour (data-time) shows English digits however they are typed or pasted
document.addEventListener('input',function(e){var x=e.target,num=x.nodeName=='INPUT'&&/^(numeric|decimal)$/.test(x.inputMode||'');if(!num)return;
 var v=unN(x.value);if(x.dataset.time!=null){v=v.replace(/[^\d:]/g,'');if(/^\d{3,}$/.test(v))v=v.slice(0,2)+':'+v.slice(2);v=v.slice(0,5)}
 if(v===x.value)return;var at=Math.min(v.length,(x.selectionStart||0)+Math.max(0,v.length-x.value.length));x.value=v;if(x===document.activeElement)x.setSelectionRange(at,at)},true);

// ---------------------------------------------------------------- the save bar
// One bar for every page with settings: it comes when something was changed and goes when it is saved or undone.
// o: {read: the values as they stand, save: sends them and gives a promise (false = not sent), undo: draws the page as it was saved, note}
var SB=null,bar=null,due=0;
function now(){try{return JSON.stringify(SB.read())}catch(e){return 'unreadable'}}
window.saveBar=function(o){SB=o;SB.was=now();draw()};
window.saveOff=function(){SB=null;draw()};
window.saveDirty=function(){return !!SB&&now()!==SB.was};
window.saveCheck=function(){if(due||!SB)return;due=requestAnimationFrame(function(){due=0;draw()})};
// goes on when nothing is left unsaved, or when the admin says so
window.saveLeave=function(go){if(!saveDirty())return go();kAsk(t('The changes of this page are not saved. Leave without saving them?'),t('Unsaved changes'),t('Leave without saving'),1).then(function(ok){if(ok){saveOff();go()}})};
function draw(){var on=saveDirty();
 if(on&&!bar){bar=document.createElement('div');bar.id='ksave';bar.setAttribute('role','region');document.body.appendChild(bar);
  bar.onclick=function(e){var b=e.target.closest('[data-s]');if(!b||!SB)return;var me=SB;if(b.dataset.s=='undo'){me.undo();return}
   var all=bar.querySelectorAll('button');all.forEach(function(x){x.disabled=true});
   Promise.resolve().then(function(){return me.save()}).then(function(r){if(r!==false&&SB===me)me.was=now()},fail).then(function(){all.forEach(function(x){x.disabled=false});draw()})}}
 if(on){bar.setAttribute('aria-label',t('Unsaved changes'));bar.innerHTML='<span class="ks-t"><b>'+t('Unsaved changes')+'</b>'+(SB.note?'<small>'+t(SB.note)+'</small>':'')+'</span><button type="button" class="b2" data-s="undo">'+t('Cancel')+'</button><button type="button" class="btn" data-s="save">'+t('Save changes')+'</button>'}
 else if(bar){bar.remove();bar=null}
 document.body.classList.toggle('has-save',on)}
['input','change','click'].forEach(function(k){document.addEventListener(k,function(){saveCheck()})});
addEventListener('beforeunload',function(e){if(saveDirty()){e.preventDefault();e.returnValue=''}});
})();

// ---------------------------------------------------------------- windows
// A window has three parts: its head (name, state, ✕) and its foot (cancel, save) stay, what is between them scrolls.
// A question comes in a layer of its own over it, so the form under it is kept.
var MF={};
function frame(b){var k=Array.prototype.slice.call(b.childNodes),is=function(n,s){return n.nodeType==1&&n.matches(s)},body=document.createElement('div');body.className='mbody';
 var head=k.filter(function(n){return is(n,'.mh')})[0],tabs=k.filter(function(n){return is(n,'.mtabs')}),foot=k.filter(function(n){return is(n,'.mfoot')})[0];
 k.forEach(function(n){if(n!==head&&n!==foot&&tabs.indexOf(n)<0)body.appendChild(n)});
 tabs.concat([body,foot]).forEach(function(n){if(n)b.appendChild(n)})}
function layer(id,html,cls){var m=$('#'+id),b=m.firstElementChild,was=m.classList.contains('on');b.className='mbox'+(cls?' '+cls:'');b.innerHTML=html;frame(b);
 b.setAttribute('role','dialog');b.setAttribute('aria-modal','true');var h=b.querySelector('.mh b');if(h){h.id=h.id||id+'_t';b.setAttribute('aria-labelledby',h.id)}
 if(!was)MF[id]=document.activeElement;m.classList.add('on');document.body.classList.add('locked');
 setTimeout(function(){if(topLayer()!==m||b.contains(document.activeElement))return;b.tabIndex=-1;var f=matchMedia('(pointer:coarse)').matches?b:(b.querySelector('.mbody input:not([type=hidden]):not([type=checkbox]):not([disabled]),.mbody textarea,.mbody k-select')||b.querySelector('.mfoot .btn')||b);
  try{f.focus({preventScroll:true})}catch(e){console.warn(e)}},60);return b}
function unlayer(id){var m=$('#'+id);if(!m.classList.contains('on'))return;m.classList.remove('on');if(!topLayer())document.body.classList.remove('locked');var f=MF[id];MF[id]=null;if(f&&f.isConnected&&f.focus)f.focus({preventScroll:true})}
function topLayer(){return $('#ask.on')||$('#modal.on')}
// something of the admin's is open over the page: a page that refreshes itself waits
function uiBusy(){return !!topLayer()||kPickOpen()}
function modal(html,cls){return layer('modal',html,cls)}
function modalOn(){return $('#modal').classList.contains('on')}
function closeModal(){unlayer('modal')}
function closeLayer(m){if(m.id=='ask')askEnd(null);else closeModal()}
document.addEventListener('keydown',function(e){var m=topLayer();if(!m)return;if(e.key=='Escape')return closeLayer(m);if(e.key!='Tab')return;
 var b=m.firstElementChild,f=$$('a[href],button:not([disabled]),input:not([type=hidden]):not([disabled]),k-select:not([disabled]),textarea:not([disabled]),summary,[tabindex]:not([tabindex="-1"])',b).filter(function(x){return x.offsetParent!==null});
 if(!f.length)return;var a=f[0],z=f[f.length-1],on=document.activeElement;if(e.shiftKey&&(on==a||on==b)){e.preventDefault();z.focus()}else if(!e.shiftKey&&on==z){e.preventDefault();a.focus()}
 else if(!b.contains(on)){e.preventDefault();a.focus()}});
$$('.modal').forEach(function(m){m.addEventListener('click',function(e){if(e.target===m)closeLayer(m)})});
// the head: its name, a second line and (st) a state
function mhead(title,sub,st){return '<div class="mh"><div class="mh-t"><b>'+esc(title)+'</b>'+(sub?'<small dir="auto">'+esc(sub)+'</small>':'')+'</div>'+(st||'')+xBtn()+'</div>'}
function xBtn(js){return '<button type="button" class="ib mx" aria-label="'+esc(t('Close'))+'" onclick="'+(js||'closeModal()')+'">'+ic('close',18)+'</button>'}
// the foot: cancel and the one main button. o: {danger, warn, no: the other word for cancel, cancel: js, form: a form's id, pre: more buttons}
function mfoot(id,label,o){o=o||{};return '<div class="mfoot">'+(o.pre||'')+'<button type="button" class="b2" onclick="'+(o.cancel||'closeModal()')+'">'+t(o.no||'Cancel')+'</button>'+
 (label?'<button type="'+(o.form?'submit" form="'+o.form:'button')+'" class="btn'+(o.danger?' bd':o.warn?' wn':'')+'" id="'+id+'"'+(o.off?' disabled':'')+'>'+label+'</button>':'')+'</div>'}

// ---------------------------------------------------------------- questions
var ASK=null;
function askEnd(v){var f=ASK;ASK=null;unlayer('ask');if(f)f(v)}
// yes or no. danger = the red button; o: {html: more under the words, tick: a sentence to agree to before the button works, warn}
function kAsk(text,title,ok,danger,o){o=o||{};if(ASK)askEnd(null);return new Promise(function(res){ASK=function(v){res(v===true)};
 layer('ask',mhead2(title||t('Are you sure?'),danger||o.warn)+'<p class="kask">'+esc(text)+'</p>'+(o.html||'')+(o.tick?'<label class="kask-tk"><input type="checkbox" id="ka_tk"><span>'+esc(o.tick)+'</span></label>':'')+
  mfoot('ka_ok',esc(ok||t('Yes')),{danger:danger,warn:o.warn,cancel:'askEnd(null)',off:!!o.tick}),'ask');
 $('#ka_ok').onclick=function(){askEnd(true)};if(o.tick)$('#ka_tk').onchange=function(){$('#ka_ok').disabled=!this.checked}})}
function mhead2(title,mark){return '<div class="mh">'+(mark?'<span class="mh-i">'+ic('warn',18)+'</span>':'')+'<div class="mh-t"><b>'+esc(title)+'</b></div>'+xBtn('askEnd(null)')+'</div>'}
function confirmDo(fn,text){kAsk(text||t('Are you sure?'),text?t('Are you sure?'):'','',1).then(function(ok){if(ok)fn()})}
// one value typed by hand: resolves the text, or null when it was left. o: {label, value, hint, type, check: gives an error text, ok, danger}
function kPrompt(title,o){o=o||{};if(ASK)askEnd(null);return new Promise(function(res){ASK=res;
 layer('ask',mhead2(title)+'<form id="kp_f"><label class="f" for="kp_v">'+esc(o.label||title)+'</label><input id="kp_v" class="ltr" type="'+(o.type||'text')+'"'+(o.num?' inputmode="numeric"':'')+' autocomplete="off" spellcheck="false" value="'+esc(o.value||'')+'" placeholder="'+esc(o.ph||'')+'">'+
  (o.hint?'<p class="hint">'+esc(o.hint)+'</p>':'')+'<p class="ferr" id="kp_e" role="alert"></p></form>'+mfoot('kp_ok',esc(o.ok||t('OK')),{cancel:'askEnd(null)',form:'kp_f',danger:o.danger}),'ask');
 $('#kp_f').onsubmit=function(e){e.preventDefault();var v=$('#kp_v').value.trim(),bad=o.check?o.check(v):'';if(bad){$('#kp_e').textContent=t(bad);return}askEnd(v)}})}

// ---------------------------------------------------------------- a state, a technical value
// g good, y needs a look, r broken, b for information, '' neutral
function kBadge(text,c){return '<span class="kbdg '+(c||'')+'"><i></i>'+esc(text)+'</span>'}
// an address, a port, a version, a size: left to right, in the technical face, never turned around by the Persian around it
function kTech(v){return '<bdi class="tech">'+esc(v==null||v===''?'—':v)+'</bdi>'}
// a value with its copy button; k = what is copied when it is not the text itself
function kCopy(v,k){return '<span class="kcp"><bdi class="tech">'+esc(v||'—')+'</bdi>'+(v?'<button type="button" class="ib" aria-label="'+esc(t('Copy'))+'" title="'+esc(t('Copy'))+'" onclick="copy(\''+jsa(k||v)+'\')">'+ic('copy',14)+'</button>':'')+'</span>'}

// ==================================================================== the parts every page is built from
// (CLAUDE.md, design rules): a page head, one row of tabs, a row of numbers, a group with one add button,
// an item row (status, flag, name, main action; tags under it; the address last), a switch with its words,
// and a sheet of the rarer actions behind "⋯" (deleting is last, apart from the rest).
// in a section with a bar of pages the bar already says where this is: the title is there for screen readers only
function kuHead(icon,title,desc,acts){var slim=V37.secOf(S.page)[3].length>1;
 return '<header class="ku-head'+(slim?' slim':'')+'">'+(slim?'':'<span class="ku-hi">'+ic(icon,22)+'</span>')+'<div class="ku-ht"><h2'+(slim?' class="vh"':'')+'>'+title+'</h2>'+(desc?'<p>'+desc+'</p>':'')+'</div>'+(acts?'<div class="ku-ha">'+acts+'</div>':'')+'</header>'}
// tabs: [[key, label]]; cnt: {key: number}
function kuTabs(page,tabs,cur,cnt){cnt=cnt||{};return tabs.map(function(x){return '<a role="tab" data-t="'+x[0]+'" href="#'+page+'/'+x[0]+'" class="'+(cur==x[0]?'on':'')+'" aria-selected="'+(cur==x[0])+'">'+t(x[1])+(cnt[x[0]]?'<em>'+N(cnt[x[0]])+'</em>':'')+'</a>'}).join('')}
// a page with tabs of its own (#page/tab): the head, the tabs and the body (#<id>); an unknown tab opens the first one
var CTABS=[['servers','Servers'],['tunnel','Tunnel'],['settings','Settings']];
function ctabOf(sub,tabs){tabs=tabs||CTABS;return tabs.some(function(x){return x[0]==sub})?sub:tabs[0][0]}
function corePage(page,id,icon,title,desc,tabs,acts){tabs=tabs||CTABS;var k=ctabOf(S.sub,tabs);if(S.sub&&k!=S.sub){location.replace('#'+page+'/'+k);return ''}
 $('#pg').innerHTML='<div class="ku">'+kuHead(icon,title,desc,acts)+'<k-tabs class="ptabs ku-tabs" id="'+id+'_tabs" role="tablist">'+kuTabs(page,tabs,k)+'</k-tabs><div id="'+id+'">'+skel()+'</div></div>';return k}
function coreTabsMark(id,k){$$('#'+id+'_tabs [data-t]').forEach(function(a){var on=a.dataset.t==k;a.classList.toggle('on',on);a.setAttribute('aria-selected',on)})}
// a panel: a title line (with its state or its button) and what is under it. o: {sub, act, id, cls, open: the body without its own padding}
function kPanel(title,body,o){o=o||{};return '<section class="pnl'+(o.cls?' '+o.cls:'')+'"'+(o.id?' id="'+o.id+'"':'')+'><div class="pnl-h"><h3>'+title+'</h3>'+(o.act?'<span class="pnl-a">'+o.act+'</span>':'')+'</div>'+(o.sub?'<p class="pnl-s">'+o.sub+'</p>':'')+(o.open?body:'<div class="pnl-b">'+body+'</div>')+'</section>'}
// a row of a panel: what it is, a line under it, its state or its buttons at the end
function kRow(name,sub,end,icon){return '<div class="krow">'+(icon?'<span class="krow-i">'+ic(icon,17)+'</span>':'')+'<span class="krow-t"><b>'+name+'</b>'+(sub?'<small>'+sub+'</small>':'')+'</span>'+(end?'<span class="krow-e">'+end+'</span>':'')+'</div>'}
// a part that is folded away until it is asked for. o: {id, key: data-xm, cls, open}
function kFold(title,body,o){o=o||{};return '<details class="secc'+(o.cls?' '+o.cls:'')+'"'+(o.id?' id="'+o.id+'"':'')+(o.key?' data-xm="'+o.key+'"':'')+(o.open?' open':'')+'><summary>'+title+'<span class="chev">'+ic('chev',15)+'</span></summary><div class="bd2">'+body+'</div></details>'}
function kEmpty(icon,title,sub,act){return '<div class="kempty">'+ic(icon,26)+'<b>'+title+'</b>'+(sub?'<p>'+sub+'</p>':'')+(act||'')+'</div>'}
// numbers: [[label, value, colour class g|y|r|'', a line under it]]
function kuStats(items){return '<div class="ku-stats">'+items.map(function(x){return '<div><small>'+x[0]+'</small><b class="'+(x[2]?'c-'+x[2]:'')+'">'+x[1]+'</b>'+(x[3]?'<em>'+x[3]+'</em>':'')+'</div>'}).join('')+'</div>'}
// a switch always has its words; the whole line is the switch
function kuSwitch(label,on,cb,sub){return '<label class="ku-sw"><span class="ku-swt"><b>'+label+'</b>'+(sub?'<small>'+sub+'</small>':'')+'</span><span class="sw"><input type="checkbox" '+(on?'checked':'')+' onchange="'+cb+'"><span></span></span></label>'}
// a switch and a text field of a form that is saved with the others (the save bar, the foot of a window).
// o: {hint, ph, val, num: a whole number, dec: a number with a fraction, time: HH:MM, k: the setting it is, wide}
function swField(id,label,on,sub){return '<label class="ku-sw" for="'+id+'"><span class="ku-swt"><b>'+label+'</b>'+(sub?'<small>'+sub+'</small>':'')+'</span><span class="sw"><input type="checkbox" id="'+id+'"'+(on?' checked':'')+'><span></span></span></label>'}
function inField(id,label,o){o=o||{};return '<div'+(o.wide?' class="wide"':'')+'><label class="f" for="'+id+'">'+label+'</label><input id="'+id+'" class="ltr"'+(o.k?' data-k="'+o.k+'"':'')+(o.num||o.time?' inputmode="numeric"':o.dec?' inputmode="decimal"':'')+(o.time?' data-time maxlength="5"':'')+
 ' autocomplete="off" spellcheck="false" value="'+esc(o.val==null?'':o.val)+'" placeholder="'+esc(o.ph||'')+'">'+(o.hint?'<small class="hint">'+o.hint+'</small>':'')+'</div>'}
// a choice list with its label. opts: [value, label, {cc: a flag, sub: a second line}] or a plain value, or groups [name, [choices]]
function optList(opts,v){return opts.map(function(o){if(Array.isArray(o)&&Array.isArray(o[1]))return '<optgroup label="'+esc(o[0])+'">'+optList(o[1],v)+'</optgroup>';
 o=[].concat(o);var x=o[2]||{};return '<option value="'+esc(o[0])+'"'+(x.cc?' data-cc="'+esc(x.cc)+'"':'')+(x.sub?' data-sub="'+esc(x.sub)+'"':'')+(String(o[0])==String(v==null?'':v)?' selected':'')+'>'+esc(o.length>1?o[1]:o[0])+'</option>'}).join('')}
function selField(id,label,v,opts,o){o=o||{};return '<div'+(o.wide?' class="wide"':'')+'><label class="f" for="'+id+'">'+label+'</label><k-select id="'+id+'"'+(o.k?' data-k="'+o.k+'"':'')+(o.off?' disabled':'')+'>'+optList(opts,v)+'</k-select>'+(o.hint?'<small class="hint">'+o.hint+'</small>':'')+'</div>'}
// a password: hidden until the eye is pressed
function pwField(id,label,o){o=o||{};return '<div'+(o.wide?' class="wide"':'')+'><label class="f" for="'+id+'">'+label+'</label><span class="pwf"><input id="'+id+'" type="password" class="ltr" autocomplete="'+(o.auto||'off')+'" placeholder="'+esc(o.ph||'')+'"><button type="button" class="ib" data-eye aria-label="'+esc(t('Show'))+'">'+ic('eye',16)+'</button></span>'+(o.hint?'<small class="hint">'+o.hint+'</small>':'')+'</div>'}
document.addEventListener('click',function(e){var b=e.target.closest&&e.target.closest('[data-eye]');if(!b)return;var i=b.parentNode.querySelector('input'),on=i.type=='password';i.type=on?'text':'password';b.innerHTML=ic(on?'eyeoff':'eye',16);b.setAttribute('aria-label',t(on?'Hide':'Show'))});
// the QR of a text, made by the panel itself
function qrInto(el,text){el.innerHTML='<div class="qr" aria-busy="true"></div>';api('GET','/api/qr?text='+encodeURIComponent(text),undefined,{blob:1}).then(function(r){var i=new Image(),q=$('.qr',el);if(!q)return;i.alt=t('QR code');i.src=URL.createObjectURL(r.blob);q.removeAttribute('aria-busy');q.appendChild(i)}).catch(fail)}
function kuTag(text,c){return '<span class="ku-tag'+(c?' '+c:'')+'">'+text+'</span>'}
// ---------------------------------------------------------------- a settings form of its own (a core's page, the cores' common part)
// spec: [key, kind, label, hint, placeholder, [another key, the value it needs]] with kind num | text | sw (on by default:
// 'sw1') | sel (its choices in the place of the placeholder); a field with a condition is there only while it holds;
// ['','more','…'] folds the rest away. The save bar comes when something was changed, and only that is sent.
var SETF={};
function setField(id,x){var n=id+'_'+x[0],w=x[5]?' data-w="'+x[5][0]+'='+x[5][1]+'"':'',hint=x[3]?t(x[3]):'';
 if(x[1]=='sw'||x[1]=='sw1')return swField(n,t(x[2]),false,hint).replace('class="ku-sw"','class="ku-sw wide"'+w).replace('type="checkbox"','type="checkbox" data-k="'+x[0]+'" disabled');
 var h=x[1]=='sel'?selField(n,t(x[2]),'',x[4].map(function(o){return [o[0],t(o[1])]}),{k:x[0],hint:hint,off:1}):inField(n,t(x[2]),{k:x[0],num:x[1]=='num',ph:x[4],hint:hint}).replace('<input ','<input disabled ');
 return h.replace('<div','<div'+w)}
function setForm(id,title,sub,spec,after){var m=spec.map(function(x){return x[1]}).indexOf('more'),all=spec.filter(function(x){return x[1]!='more'}),one=function(x){return setField(id,x)};SETF[id]={spec:all,after:after};
 return kPanel(t(title),'<div class="setf in" id="'+id+'">'+(m<0?all:all.slice(0,m)).map(one).join('')+(m<0?'':'<div class="wide">'+kFold(t(spec[m][2]),'<div class="setf in">'+all.slice(m).map(one).join('')+'</div>')+'</div>')+'</div>',{sub:sub?t(sub):''})}
function setEl(id,k){return $('#'+id+'_'+k)}
function setVal(e){return e.type=='checkbox'?(e.checked?'1':'0'):unN(e.value).trim()}
function setVals(ids){var b={};ids.forEach(function(id){SETF[id].spec.forEach(function(x){b[x[0]]=setVal(setEl(id,x[0]))})});return b}
function setShow(id){$$('#'+id+' [data-w]').forEach(function(e){var w=e.dataset.w.split('=');e.hidden=w[1].split(',').indexOf(setVal(setEl(id,w[0])))<0})}
// fills the forms of the page from one read of the settings
function setFill(ids){return api('GET','/api/settings').then(function(s){if(!ids.every(function(id){return $('#'+id)}))return;
  ids.forEach(function(id){SETF[id].spec.forEach(function(x){var e=setEl(id,x[0]),v=s[x[0]]==null?'':String(s[x[0]]);e.disabled=false;if(e.type=='checkbox')e.checked=x[1]=='sw1'?v!='0':v=='1';else e.value=v});
   $('#'+id).onchange=function(){setShow(id)};setShow(id)});
  var was=setVals(ids),read=function(){return setVals(ids)};
  saveBar({read:read,undo:function(){return setFill(ids)},save:function(){var v=read(),b={};Object.keys(v).forEach(function(k){if(v[k]!==was[k])b[k]=v[k]});
   return api('PUT','/api/settings',b).then(function(){toast(t('Saved'));return setFill(ids)}).then(function(){ids.forEach(function(id){if(SETF[id].after)SETF[id].after()})})}})}).catch(fail)}

// ---------------------------------------------------------------- one row open at a time (tunnels, the servers of a core)
// The arrow of a row opens it and closes the one open before it; leaving the page, or saving what is in it, closes it.
// Only the open row's body is drawn; a refresh leaves a row alone while something is being typed in it.
// o: {acts: buttons beside the head that do not open it, sub: lines under the head that are always there}
var KAcc={open:{},draw:{},anim:''};
function accRow(g,key,head,body,cls,o){o=o||{};var op=KAcc.open[g]==key,an=op&&KAcc.anim==g+'|'+key;
 return '<div class="kxr'+(op?' open':'')+(cls?' '+cls:'')+'" data-acc="'+esc(g)+'" data-key="'+esc(key)+'">'+
  (o.acts?'<div class="kxr-top">':'')+'<button type="button" class="kxr-h" onclick="accToggle(\''+jsa(g)+'\',\''+jsa(key)+'\')" aria-expanded="'+op+'">'+head+'<span class="chev">'+ic('chev',16)+'</span></button>'+(o.acts?'<span class="kxr-a">'+o.acts+'</span></div>':'')+(o.sub?'<div class="kxr-s">'+o.sub+'</div>':'')+
  (op?'<div class="kxr-b'+(an?' anim':'')+'"><div class="kxr-in">'+body()+'</div></div>':'')+'</div>'}
function accEl(g){return document.querySelector('.kxr.open[data-acc="'+g+'"] .kxr-b')}
function accToggle(g,key){var next=KAcc.open[g]==key?'':key,old=accEl(g);
 var go=function(){KAcc.open[g]=next;KAcc.anim=next?g+'|'+next:'';if(KAcc.draw[g])KAcc.draw[g](true);KAcc.anim='';
  var b=accEl(g);if(!b||!b.classList.contains('anim'))return;var h=b.scrollHeight;b.style.height='0px';b.classList.add('shut');b.offsetHeight;
  b.style.height=h+'px';b.classList.remove('shut');setTimeout(function(){b.style.height='';b.classList.remove('anim')},220);
  var r=b.parentNode.getBoundingClientRect();if(r.bottom>window.innerHeight-70)b.parentNode.scrollIntoView({block:'nearest',behavior:'smooth'})};
 if(old){old.style.height=old.scrollHeight+'px';old.offsetHeight;old.classList.add('shut');old.style.height='0px';setTimeout(go,180)}else go()}
function accClose(g){if(KAcc.open[g])accToggle(g,KAcc.open[g])}
// something typed (or focused) in the open row of group g: a refresh does not redraw it
function accBusy(g){var b=accEl(g);return !!b&&(!!b.dataset.dirty||typingIn(b))}
function typingIn(b){var a=document.activeElement;return !!a&&b.contains(a)&&/^(INPUT|TEXTAREA|K-SELECT)$/.test(a.tagName)}
document.addEventListener('input',function(e){var b=e.target.closest&&e.target.closest('.kxr-b,#srvm');if(b)b.dataset.dirty='1'});
document.addEventListener('keydown',function(e){if(e.key=='Escape'&&!uiBusy())Object.keys(KAcc.open).forEach(accClose)});

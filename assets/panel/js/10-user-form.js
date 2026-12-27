// ==================================================================== users: the form of a new user and of an old one
// One window for both: who it is, how much and how long (with quick adds), the tier with its cores, the servers, a note.
// The tier of a user is changed here and nowhere else.
var UF_KEEP=null,UF_HAD=[];
var UF_CORES=[['xray','Xray','xray'],['hy2','Hysteria2','globe'],['awg','AmneziaWG','security'],['wg','WireGuard','shield2']];
var UF_DAY=86400,NAME_ERR='name: English letters and digits only, 3-12 characters, starting with a letter (like mahtab87)';
// user / config names: English letters and digits, 3-12, starting with a letter (WireGuard apps refuse other names)
function nameOk(v){return /^[A-Za-z][A-Za-z0-9]{2,11}$/.test(v)}
function timeVal(ts){return ts?jdate(ts,true).split(' ')[1]:'23:59'}
// the end typed in the form: 0 = never, NaN = not a date
function readExp(){return dateTs($('#f_date').value,$('#f_time').value)}
function prevExp(){var el=$('#f_prev'),ts=readExp();el.className='hint'+(isNaN(ts)?' ferr':'');el.innerHTML=isNaN(ts)?t('Invalid date'):ts?leftTxt(ts)+(S.lang=='fa'?' · '+kTech(new Date((ts+TZ_TEHRAN)*1000).toISOString().slice(0,10)):''):t('No end date')}
// the quick buttons change the fields as typing would
function ufSet(id,v){var e=$(id);e.value=v;e.dispatchEvent(new Event('input',{bubbles:true}))}
function qDays(n){if(!n){ufSet('#f_date','');return}var cur=readExp(),now=Math.floor(Date.now()/1000);if(isNaN(cur)||cur<now)cur=now;cur+=n*UF_DAY;ufSet('#f_time',timeVal(cur));ufSet('#f_date',jdate(cur))}
// the GB go on top of what is left
function qGB(n,u){var cur=+$('#f_gb').value||0,used=u?u.traffic_used_gb:0,base=cur>0?Math.max(cur,used):0;ufSet('#f_gb',n?Math.round((base+n)*100)/100:0)}
function ufSec(title,body,sub){return '<section class="uf-sec"><h4>'+title+'</h4>'+(sub?'<p class="hint">'+sub+'</p>':'')+body+'</section>'}
function ufForm(u){var protos=u?u.protocols.split(','):[],un=u?u.nodes.split(',').filter(Boolean):[],me=S.me||{},gb=me.def_gb!=null&&me.def_gb!==''?+me.def_gb:30,exp=u?u.expires_ts:Math.floor(Date.now()/1000)+Math.max(1,+me.def_days||30)*UF_DAY,
  pills=function(id,key,label,l){return '<div class="wide"><span class="f">'+t(label)+'</span><div class="pills" id="'+id+'">'+l.map(function(n){return '<button type="button" data-'+key+'="'+n+'">'+(n?'<bdi class="tech">+'+n+'</bdi>':t('Unlimited'))+'</button>'}).join('')+'</div></div>'};
 return '<div class="uf">'+ufSec(t('Details'),'<div class="setf in">'+
   inField('f_name',t('Username'),{val:u?u.username:'',ph:u?'':t('Optional, created if empty'),hint:t('3 to 12 English letters and digits, starting with a letter')})+
   inField('f_conn',t('Simultaneous connections'),{val:u?u.max_connections:Math.max(1,+me.def_conns||1),num:1,hint:t('0 = unlimited')})+
   (u?'':inField('f_count',t('How many users'),{val:1,num:1,hint:t('Up to 200 at once, with names made by the panel')}))+'</div>'+swField('f_en',t('The account is active'),u?u.enabled!==false:true))+
  ufSec(t('Volume and time'),'<div class="setf in">'+inField('f_gb',t('Volume (GB)'),{val:u?u.traffic_limit_gb:gb,dec:1,hint:t('0 = unlimited'),wide:1})+pills('qg','qg','Add volume (GB)',[20,50,100,0])+
   '<div class="uf-exp wide">'+inField('f_date',t(S.lang=='fa'?'Expiry date (Jalali)':'Expiry date'),{val:exp?jdate(exp):'',num:1,ph:S.lang=='fa'?'1405/01/01':'2026-01-31'}).replace('inputmode="numeric" ','')+inField('f_time',t('Time'),{val:timeVal(exp),time:1})+'<small class="hint" id="f_prev" aria-live="polite"></small></div>'+pills('qd','qd','Add days',[30,60,90,365,0])+'</div>')+
  ufServices(protos,un,u?u.tier:'',u?u.strict!==false:true)+
  ufSec(t('Note'),'<label class="vh" for="f_note">'+t('Note')+'</label><textarea id="f_note" rows="2" placeholder="'+esc(t('Only you see it'))+'">'+esc(u?u.notes:'')+'</textarea>')+
  (u?ufSec(t('Subscription link'),'<button type="button" class="b2 wn" id="s_rg">'+ic('refresh',15)+'<span>'+t('Make a new link')+'</span></button>',t('The old link and its configs stop working at once.')):'')+'</div>'}
function wireForm(u){$('#f_date').oninput=prevExp;$('#f_time').oninput=prevExp;prevExp();ufWire();
 $('#qd').onclick=function(e){var b=e.target.closest('[data-qd]');if(b)qDays(+b.dataset.qd)};$('#qg').onclick=function(e){var b=e.target.closest('[data-qg]');if(b)qGB(+b.dataset.qg,u)}}
// the form as the server takes it; what is wrong is said and nothing is sent
function formBody(){var bad=function(m){toast(m,1);return null},ts=readExp(),gb=+$('#f_gb').value,cn=+$('#f_conn').value,pr=$$('.f_pr').filter(function(x){return x.checked}).map(function(x){return x.value}),ns=ufNodes(),g=$('#uf_srvs');
 if(isNaN(ts))return bad(t('Invalid date'));if(!(gb>=0))return bad(t('Volume (GB)')+': '+t('write a number'));if(!(cn>=0&&Math.floor(cn)==cn))return bad(t('Simultaneous connections')+': '+t('write a number'));
 if(!pr.length)return bad(t('Pick at least one core'));if(g&&g.dataset.auto=='0'&&!ns.length)return bad(t('Pick at least one server, or Auto'));
 return {expires_ts:ts,traffic_limit_gb:gb,max_connections:cn,protocols:pr,nodes:ns,notes:$('#f_note').value,tier:ufTier(),enabled:$('#f_en').checked}}
function newUser(){modal(mhead(t('New user'))+ufForm(null)+mfoot('f_save',t('Create the user')),'wide uedit');wireForm(null);
 $('#f_save').onclick=function(){var b=formBody(),me=this,n=+$('#f_count').value;if(!b)return;b.username=$('#f_name').value.trim();if(b.username&&!nameOk(b.username))return toast(t(NAME_ERR),1);if(!(n>=1&&n<=200&&Math.floor(n)==n))return toast(t('How many users')+': 1-200',1);b.count=n;me.disabled=true;
  api('POST','/api/users',b).then(function(r){toast(t('Saved'));closeModal();if(S.page!='users')return;S.filter='all';return loadUsers().then(function(){var u=r&&r.length==1&&findU(r[0].id);if(u)editUser(u.id,'link')})}).catch(function(e){me.disabled=false;fail(e)})}}
function userEditModal(id){var u=findU(id);if(!u)return;modal(mhead(t('Edit user'),u.username)+ufForm(u)+mfoot('f_save',t('Save changes')),'wide uedit');wireForm(u);
 $('#f_save').onclick=function(){var b=formBody(),nm=$('#f_name').value.trim(),me=this;if(!b)return;if(nm&&nm!=u.username){if(!nameOk(nm))return toast(t(NAME_ERR),1);b.username=nm}me.disabled=true;
  api('PUT','/api/users/'+u.id,b).then(function(){toast(t('Saved'));closeModal();return loadUsers()}).catch(function(e){me.disabled=false;fail(e)})};
 $('#s_rg').onclick=function(){kAsk(t('Every device of {n} that uses the old link is cut off and has to be set up again.').replace('{n}',u.username),t('Make a new link?'),t('Make a new link'),0,{warn:1,tick:t('I know that the old link stops working')}).then(function(ok){if(!ok)return;
  return api('POST','/api/users/'+u.id+'/regen').then(function(){toast(t('Done'));return loadUsers()}).then(function(){editUser(id,'link')})}).catch(fail)}}

// ---- the tier with its cores, and the servers
function tierOfProtos(protos){var ps=protos.filter(Boolean);
 if(!ps.length||ps.some(function(p){return TIER_WIDE.pro.indexOf(p)<0}))return 'vip';
 return ps.some(function(p){return p=='wg'||p=='awg'})?'pro':'basic'}
function ufServices(protos,un,tier,strict){tier=tierKey(tier)||(protos.length?tierOfProtos(protos):'');UF_KEEP=strict===false&&tier?tier:null;UF_HAD=protos.slice();
 // only servers that carry users (never the panel-only machine or an Iran entry)
 var nodes=(S.nodes||[]).filter(function(n){return n.role!='panel'&&n.role!='iran'});
 // a new user: the «New users» default tier with exactly its cores
 if(!tier){tier=tierKey((S.me&&S.me.default_tier)||'vip')||'vip';protos=TIER_CORES[tier].slice()}
 return ufSec(t('Subscription tier and cores'),'<div class="uf-tier" id="uf_tier" role="radiogroup" aria-label="'+esc(t('Subscription tier'))+'">'+TIER_KEYS.map(function(k){
   return '<button type="button" role="radio" data-tier="'+k+'" aria-checked="'+(k==tier)+'"'+(k==tier?' class="on"':'')+'>'+crown(k,18)+'<b>'+tierName(k)+'</b></button>'}).join('')+'</div>'+
  '<div class="uf-cores" id="uf_cores" role="group" aria-label="'+esc(t('Cores of this user'))+'">'+UF_CORES.map(function(c){
   return '<label class="uf-core" style="--pc:'+PCOL[c[0]]+'" data-core="'+c[0]+'">'+ic(c[2],16)+'<span class="nm"><b class="ltr">'+c[1]+'</b><small>'+t('Outside the tier')+'</small></span>'+
    '<span class="sw"><input type="checkbox" class="f_pr" value="'+c[0]+'"'+(protos.indexOf(c[0])>=0?' checked':'')+' aria-label="'+esc(c[1])+'"><span></span></span></label>'}).join('')+'</div>')+
  (nodes.length?ufSec(t('Servers'),'<div class="ufilt two" role="group"><button type="button" class="uf-b" data-au="1">'+t('Auto (by tier)')+'</button><button type="button" class="uf-b" data-au="0">'+t('Choose by hand')+'</button></div>'+
   '<div class="uf-srvs" id="uf_srvs" role="group" aria-label="'+esc(t('Servers'))+'" data-auto="'+(un.length?'0':'1')+'">'+nodes.map(function(n){var tg=nodeTiers(n);
    return '<label class="uf-srv" data-tiers="'+tg.join(',')+'" data-acc="'+(n.accept_all!==false?'1':'0')+'"><input type="checkbox" class="f_nd" value="'+esc(n.id)+'"'+(un.indexOf(n.id)>=0?' checked':'')+'>'+
     flagOf(n.cc)+'<bdi>'+esc(n.name)+'</bdi></label>'}).join('')+'</div>',t('Auto: every server that serves this tier, new ones too.')):'')}
function ufTier(){var b=$('#uf_tier [aria-checked=true]');return b?b.dataset.tier:'vip'}
// the servers the account is on: «Auto» = []; else the ticked ones
function ufNodes(){var g=$('#uf_srvs');if(!g||g.dataset.auto=='1')return [];return $$('.f_nd',g).filter(function(x){return x.checked}).map(function(x){return x.value})}
function ufWire(){var g=$('#uf_srvs');
 var mark=function(){var k=ufTier(),set=(k===UF_KEEP?TIER_WIDE:TIER_CORES)[k];
  $$('.uf-core').forEach(function(c){var x=$('.f_pr',c),out=set.indexOf(c.dataset.core)<0;if(out)x.checked=false;x.disabled=out;c.classList.toggle('on',x.checked);c.classList.toggle('out',out)});
  if(!g)return;var auto=g.dataset.auto=='1';$$('.uf [data-au]').forEach(function(b){var on=(b.dataset.au=='1')==auto;b.classList.toggle('on',on);b.setAttribute('aria-pressed',on)});
  $$('.uf-srv',g).forEach(function(l){var x=$('.f_nd',l),fits=l.dataset.tiers.split(',').indexOf(k)>=0;if(auto)x.checked=fits&&l.dataset.acc=='1';l.classList.toggle('on',x.checked);l.classList.toggle('dim',!fits)})};
 $$('#uf_tier [data-tier]').forEach(function(b){b.onclick=function(){var k=b.dataset.tier;
  $$('#uf_tier [data-tier]').forEach(function(x){x.classList.toggle('on',x==b);x.setAttribute('aria-checked',x==b)});
  // back on the tier an older account has: its own cores again (never a silent loss of one)
  var set=k===UF_KEEP?UF_HAD:TIER_CORES[k];$$('.uf-core .f_pr').forEach(function(x){x.checked=set.indexOf(x.value)>=0});mark()}});
 $$('.uf-core .f_pr').forEach(function(x){x.onchange=mark});
 if(g){$$('.f_nd',g).forEach(function(x){x.onchange=function(){g.dataset.auto='0';mark()}});$$('.uf [data-au]').forEach(function(b){b.onclick=function(){g.dataset.auto=b.dataset.au;mark()}})}
 mark()}

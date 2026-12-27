// ==================================================================== security
// Four tabs, each saves only what it shows: the state and the last logins, signing in (login, 2FA, session length), who is
// signed in (sessions, API tokens) and from where (IP lists).
var SECT=[['ov','Overview'],['login','Login'],['sess','Sessions'],['acc','Access']];
window.p_security=function(){var k=corePage('security','sec','security',t('Security'),t('Login, 2FA, sessions and IP access'),SECT);if(k)secLoad(k)};
window.tab_security=function(sub){var k=ctabOf(sub,SECT);if(k!=sub){location.replace('#security/'+k);return}coreTabsMark('sec',k);secLoad(k)};
function secLoad(k){return api('GET','/api/security').then(function(s){S.sec=s;if($('#sec')&&S.page=='security'&&ctabOf(S.sub,SECT)==k)secDraw(k)}).catch(function(e){var el=$('#sec');if(el&&!S.sec)el.innerHTML=kEmpty('warn',t('Could not load'));fail(e)})}
function secAgain(){return secLoad(ctabOf(S.sub,SECT))}
function secDraw(k){saveOff();$('#sec').innerHTML={ov:secOv,login:secLogin,sess:secSess,acc:secAcc}[k](S.sec);({login:secLoginWire,acc:secAccWire}[k]||function(){})(S.sec)}

// ---------------------------------------------------------------- the state, once
function secOv(s){var on=function(b){return kBadge(t(b?'On':'Off'),b?'g':'r')},lim=!!(s.ip_allow||s.ip_deny),rows=[
  kRow(t('Two-step login (2FA)'),s.totp_on?t('A code of the phone is asked at every login'):t('Off: whoever has the password can sign in'),s.totp_on?on(1):on(0)+'<a class="b2 sm" href="#security/login">'+t('Turn on')+'</a>','key'),
  kRow(t('IP restriction'),t(lim?'Only the allowed addresses reach the panel':'The panel opens from every address'),kBadge(t(lim?'On (limited)':'Off (open)'),lim?'g':'')+'<a class="b2 sm" href="#security/acc">'+t('Set')+'</a>','globe'),
  kRow(t('HTTPS only'),s.https_only?t('On: the panel listens only behind HTTPS'):t('The panel also listens without HTTPS (PANEL_BIND)'),s.https_only?on(1):kBadge(t('Needs a look'),'y'),'lock'),
  kRow(t('Login and subscription rate limit'),t('Wrong passwords lock the address for a while'),on(1),'clock'),
  kRow(t('Active sessions'),t('Signed in as')+' '+kTech(s.admin_user),'<b>'+N(s.sessions.length)+'</b><a class="b2 sm" href="#security/sess">'+t('View')+'</a>','pc')];
 var lg=s.logins||[],row=function(l){return kRow('<bdi>'+esc(l.username||'—')+'</bdi>',kTech(l.ip)+' · '+kTech(fmtDate(l.ts,1)),kBadge(t(l.ok?'Successful':'Failed'),l.ok?'g':'r'))};
 return kPanel(t('Security status'),rows.join(''),{open:1,act:s.totp_on&&s.https_only?kBadge(t('Good'),'g'):kBadge(t('Needs attention'),s.totp_on?'y':'r')})+
  kPanel(t('Login history'),lg.length?lg.slice(0,6).map(row).join('')+(lg.length>6?kFold(t('Show more')+' ('+N(lg.length-6)+')',lg.slice(6).map(row).join('')):''):kEmpty('clock',t('No login yet')),{open:1})}

// ---------------------------------------------------------------- signing in
function secLogin(s){return kPanel(t('Change login'),'<div class="setf in">'+inField('cp_u',t('New username (optional)'),{ph:s.admin_user})+pwField('cp_p',t('New password (at least 12 characters)'),{auto:'new-password'})+'</div>',{sub:t('The current password is asked when you save.')})+
 kPanel(t('Two-step login'),'<div class="row">'+(s.totp_on?'<button type="button" class="b2 bd" onclick="totpOff()">'+t('Disable 2FA')+'</button>':'<button type="button" class="btn" onclick="totpSetup()">'+t('Enable 2FA')+'</button>')+'</div>'+
  swField('ip_f',t('Enforce 2FA for admin'),s.force_2fa,t('Nobody can sign in without a code')),{sub:t('TOTP with apps like Google Authenticator / 2FAS'),act:kBadge(t(s.totp_on?'On':'Off'),s.totp_on?'g':'r')})+
 kPanel(t('Session length'),'<div class="setf in">'+inField('ip_h',t('Session lifetime (hours)'),{num:1,val:s.session_hours,hint:t('After this long without use the password is asked again.')})+'</div>')}
function secLoginWire(s){saveBar({read:function(){return [$('#cp_u').value.trim(),$('#cp_p').value,$('#ip_f').checked,$('#ip_h').value.trim()]},undo:function(){secDraw('login')},
 save:function(){var u=$('#cp_u').value.trim(),p=$('#cp_p').value,f=$('#ip_f').checked,h=+$('#ip_h').value,pol=f!==!!s.force_2fa||h!==+s.session_hours;
  if(p&&p.length<12)throw new Error(t('New password (at least 12 characters)'));
  if(!(h>=1&&h<=8760&&h===Math.floor(h)))throw new Error(t('Session lifetime (hours)')+': 1-8760');
  return askPass(function(pw){return (pol?secPolicy(pw,{force_2fa:f,session_hours:h}):Promise.resolve()).then(function(){return u||p?api('POST','/api/security/password',{current:pw,username:u,password:p}):null}).then(function(){toast(t('Saved'));return secAgain()})})}})}
// the policy is one record on the server: what this tab does not show goes back as it was
function secPolicy(pw,ch){var s=S.sec;return api('POST','/api/security/policy',Object.assign({ip_allow:s.ip_allow,ip_deny:s.ip_deny,session_hours:+s.session_hours||24,force_2fa:!!s.force_2fa},ch,{current:pw}))}

// ---------------------------------------------------------------- who is signed in
// what a browser calls itself, in two words
function uaName(ua){var b=[[/Edg\//,'Edge'],[/OPR\//,'Opera'],[/SamsungBrowser/,'Samsung Internet'],[/Firefox\/|FxiOS/,'Firefox'],[/CriOS|Chrome\//,'Chrome'],[/Safari\//,'Safari'],[/curl/i,'curl'],[/python/i,'Python']].filter(function(x){return x[0].test(ua)})[0],
  o=[[/Android/,'Android'],[/iPhone|iPad|iOS/,'iOS'],[/Windows/,'Windows'],[/Mac OS X/,'macOS'],[/CrOS/,'ChromeOS'],[/Linux/,'Linux']].filter(function(x){return x[0].test(ua)})[0];
 return {name:[b&&b[1],o&&o[1]].filter(Boolean).join(' · ')||t('Unknown device'),icon:/Mobi|Android|iPhone/.test(ua)?'phone':'pc'}}
// rights a token can have (the panel's scopes); «nodes» is servers and tunnels
var TOKSC=[['nodes','Servers and tunnels'],['users:read','Read users'],['users:write','Users (read and change)'],['settings','Settings'],['backup','Backup'],['admin','Everything (like the admin)']];
function tokScopes(v){return String(v||'').split(/[\s,]+/).filter(Boolean).map(function(k){var x=TOKSC.filter(function(z){return z[0]==k})[0];return kuTag(x?t(x[1]):kTech(k),k=='admin'?'y':'')}).join(' ')}
function secSess(s){var ses=s.sessions.map(function(x){var cur=x.id==s.current_session,u=uaName(x.ua||'');
  return kRow('<bdi class="ltr">'+esc(u.name)+'</bdi>'+(cur?' '+kBadge(t('This device'),'g'):''),kTech(x.ip)+' · '+agoS(x.last_seen)+(x.ua?'<details class="kua"><summary>User-Agent</summary>'+kTech(x.ua)+'</details>':''),
   cur?'':'<button type="button" class="b2 bd sm" onclick="sessDel(\''+jsa(x.id)+'\')">'+t('Log out')+'</button>',u.icon)}).join(''),
  tok=(s.tokens||[]).map(function(k){return kRow('<bdi>'+esc(k.name)+'</bdi> '+kTech(k.prefix+'…'),'<span class="ktags">'+tokScopes(k.scopes)+'</span><span>'+t('Made on')+' '+kTech(fmtDate(k.created,1))+'</span> · <span>'+(k.last_used?t('Last used')+' '+agoS(k.last_used):t('never used'))+'</span>',
   '<button type="button" class="ib bd" onclick="tokDel('+(+k.id)+')" aria-label="'+esc(t('Delete'))+' · '+esc(k.name)+'">'+ic('trash',16)+'</button>','key')}).join('');
 return kPanel(t('Active sessions'),ses,{open:1,sub:t('Devices and IPs logged in to the panel'),act:s.sessions.length>1?'<button type="button" class="b2 bd sm" onclick="revokeOthers()">'+t('Log out others')+'</button>':''})+
  // a key for a script or a helper with only some rights (shown once, when it is made)
  kPanel(t('API tokens'),tok||kEmpty('key',t('No API token')),{open:1,sub:t('A key with only some rights, for a script or for someone helping you. Delete it when the work is done.'),act:'<button type="button" class="b2 sm" onclick="tokNew()">'+ic('plus',15)+'<span>'+t('Create API token')+'</span></button>'})}
function revokeOthers(){confirmDo(function(){api('POST','/api/security/revoke-others').then(secAgain).catch(fail)},t('Every other device is signed out of the panel.'))}
function sessDel(id){confirmDo(function(){api('DELETE','/api/security/sessions/'+id).then(secAgain).catch(fail)},t('This device is signed out of the panel.'))}
function tokDel(id){var k=(S.sec.tokens||[]).filter(function(x){return +x.id==id})[0]||{};confirmDo(function(){api('DELETE','/api/security/tokens/'+id).then(secAgain).catch(fail)},t('Delete the token {n}? What uses it stops working at once.').replace('{n}',k.name||''))}
function tokNew(){modal(mhead(t('Create API token'))+inField('tk_n',t('Name'),{ph:'tunnels'})+'<label class="f">'+t('Rights')+'</label>'+
  TOKSC.map(function(x){return '<label class="chk"><input type="checkbox" class="tk_s" value="'+x[0]+'"'+(x[0]=='nodes'?' checked':'')+'><span><b>'+t(x[1])+'</b> <small class="ltr muted">'+x[0]+'</small></span></label>'}).join('')+mfoot('tk_go',t('Create token')));
 $('#tk_n').maxLength=40;
 $('#tk_go').onclick=function(){var sc=$$('.tk_s').filter(function(c){return c.checked}).map(function(c){return c.value}),nm=$('#tk_n').value.trim()||'token';
  askPass(function(pw){return api('POST','/api/security/tokens',{name:nm,scopes:sc,current:pw}).then(function(r){
   modal(mhead(t('API token'))+'<p class="sub">'+t('Copy it now: it is shown only this once.')+'</p><pre class="cmd ltr">'+esc(r.token)+'</pre>'+mfoot('tk_cp',ic('copy',15)+' '+t('Copy'),{no:'Close'}));
   $('#tk_cp').onclick=function(){copy(r.token)};return secAgain()})}).catch(fail)}}

// ---------------------------------------------------------------- from where
function secAcc(s){return kPanel(t('IP restriction'),'<div class="setf in"><div><label class="f" for="ip_a">'+t('Allowed IPs (Allow)')+'</label><textarea id="ip_a" class="ltr" rows="5" spellcheck="false" placeholder="198.51.100.7&#10;203.0.113.0/24">'+esc(s.ip_allow)+'</textarea><small class="hint">'+t('Empty = every address is allowed')+'</small></div>'+
   '<div><label class="f" for="ip_d">'+t('Blocked IPs (Deny)')+'</label><textarea id="ip_d" class="ltr" rows="5" spellcheck="false" placeholder="192.0.2.0/24">'+esc(s.ip_deny)+'</textarea></div></div>'+
   '<div class="row"><button type="button" class="b2" id="ip_me">'+ic('plus',15)+'<span>'+t('Add my current IP')+'</span></button><span class="muted">'+t('Your IP')+': '+kTech(s.my_ip)+'</span></div>',{sub:t('One IP address or CIDR per line. Only the admin panel is limited, not the users.')})+
 '<a class="klink" href="#firewall"><span>'+ic('shield2',18)+'</span><div><b>'+t('Firewall of the servers')+'</b><small>'+t('The open ports of every server and their switch are on the Firewall page.')+'</small></div>'+ic('ext',16)+'</a>'}
function secAccWire(s){$('#ip_me').onclick=function(){var a=$('#ip_a'),l=a.value.split('\n').map(function(x){return x.trim()}).filter(Boolean);if(l.indexOf(s.my_ip)>=0)return toast(t('Your IP is already in the list'),'i');l.push(s.my_ip);a.value=l.join('\n');saveCheck()};
 saveBar({read:function(){return [$('#ip_a').value,$('#ip_d').value]},undo:function(){secDraw('acc')},
  save:function(){return askPass(function(pw){return secPolicy(pw,{ip_allow:$('#ip_a').value,ip_deny:$('#ip_d').value}).then(function(){toast(t('Saved'));return secAgain()})})}})}

// ---------------------------------------------------------------- the password again (step-up)
// a change of the security asks for the admin's password again; gives what cb gives, or false when it was left
function askPass(cb){return kPrompt(t('Confirm with your password'),{label:t('Current password'),type:'password',ok:t('Confirm')}).then(function(pw){return pw?cb(pw):false})}
function totpSetup(){askPass(function(pw){return api('POST','/api/security/2fa/setup',{current:pw}).then(function(r){
 modal(mhead(t('Enable 2FA'))+'<p class="muted">'+t('Scan with your authenticator app, then enter the 6-digit code')+'</p><div class="qr">'+r.qr+'</div><div class="row kcenter">'+kCopy(r.secret)+'</div>'+inField('tf_c',t('2FA code'),{num:1,ph:'123456'})+mfoot('tf_go',t('Confirm')));
 $('#tf_c').maxLength=6;$('#tf_go').onclick=function(){api('POST','/api/security/2fa/enable',{code:$('#tf_c').value}).then(function(){closeModal();toast(t('Two-step login is on'));return secAgain()}).catch(fail)}})}).catch(fail)}
function totpOff(){kPrompt(t('Disable 2FA'),{label:t('2FA code'),num:1,ph:'123456',ok:t('Disable 2FA'),danger:1}).then(function(c){if(!c)return;return askPass(function(pw){return api('POST','/api/security/2fa/disable',{code:c,current:pw}).then(function(){toast(t('Two-step login is off'));return secAgain()})})}).catch(fail)}

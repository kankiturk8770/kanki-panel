// Kanki Panel: the whole panel script.

// ==================================================================== subscription tiers
// Three nested tiers: BASIC (Xray + Hysteria2), PRO (+ AmneziaWG + WireGuard), VIP (every core and the Kanki app).
// Picking a tier ticks its default cores (each can still be switched by hand); a core outside the tier is locked
// (the server refuses it too). Servers: «Auto» = every server tagged for the tier; a tap on one picks them by hand.
var TIER_KEYS=['basic','pro','vip'];
// what each is called (the keys basic / pro / vip stay in the data)
function tierName(k){return t({basic:'Xray',pro:'Amnezia and WireGuard',vip:'Kanki VPN'}[k])}
var TIER_CORES={basic:['xray','hy2'],pro:['awg','wg'],vip:['xray','hy2','awg','wg']};
// an account from before 3.82 keeps its tier's older, wider set while it stays in that tier (PRO still had V2Ray)
var TIER_WIDE={basic:['xray','hy2'],pro:['xray','hy2','awg','wg'],vip:['xray','hy2','awg','wg']};
// the names before 3.78 still read: v2ray = basic, gaming / game = pro, combo = vip
function tierKey(k){k=String(k||'').toLowerCase();return k=='v2ray'?'basic':(k=='gaming'||k=='game')?'pro':k=='combo'?'vip':(TIER_CORES[k]?k:'')}
// 3.80: the three tier crowns (the same drawing in the panel, the mini app and the subscription page): Silver = BASIC,
// Orange = PRO, jeweled Gold = VIP. Their gradients live once in KC_DEFS (an off-screen <svg> put in the page once).
var KC_DEFS='<svg width="0" height="0" style="position:absolute;width:0;height:0;overflow:hidden" aria-hidden="true" focusable="false"><defs>'+
 '<linearGradient id="kcg-basic" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#F8FAFC"/><stop offset=".5" stop-color="#CBD5E1"/><stop offset="1" stop-color="#94A3B8"/></linearGradient>'+
 '<linearGradient id="kcg-pro" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#FED7AA"/><stop offset=".45" stop-color="#FB923C"/><stop offset="1" stop-color="#F97316"/></linearGradient>'+
 '<linearGradient id="kcg-vip" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#FDE047"/><stop offset=".5" stop-color="#FBBF24"/><stop offset="1" stop-color="#F59E0B"/></linearGradient>'+
 '</defs></svg>';
function crown(k,sz){k=k=='pro'||k=='vip'?k:'basic';var s=sz||16,g='url(#kcg-'+k+')',ed={basic:'#64748B',pro:'#C2410C',vip:'#B45309'}[k],n=esc(tierName(k));
 var h='<svg class="kc kc-'+k+'" width="'+s+'" height="'+s+'" viewBox="0 0 24 24" role="img" aria-label="'+n+'"><title>'+n+'</title>'+
  '<path d="M3.2 8.7 7.5 12.4 12 5.6l4.5 6.8 4.3-3.7-1.6 8.6H4.8z" fill="'+g+'" stroke="'+ed+'" stroke-width=".9" stroke-linejoin="round"/>'+
  '<rect x="4.4" y="17.3" width="15.2" height="2.8" rx="1.2" fill="'+g+'" stroke="'+ed+'" stroke-width=".9"/>'+
  '<circle cx="3.2" cy="7.9" r="1.6" fill="'+g+'" stroke="'+ed+'" stroke-width=".6"/><circle cx="12" cy="4.4" r="1.7" fill="'+g+'" stroke="'+ed+'" stroke-width=".6"/><circle cx="20.8" cy="7.9" r="1.6" fill="'+g+'" stroke="'+ed+'" stroke-width=".6"/>'+
  '<path d="M7.6 14.6h8.8" stroke="#fff" stroke-opacity=".35" stroke-width=".8" stroke-linecap="round"/>';
 if(k=='vip')h+='<circle cx="12" cy="4.4" r=".85" fill="#F43F5E"/><circle cx="3.2" cy="7.9" r=".75" fill="#34D399"/><circle cx="20.8" cy="7.9" r=".75" fill="#38BDF8"/>'+
  '<circle cx="8" cy="18.7" r=".9" fill="#34D399"/><rect x="11.15" y="17.85" width="1.7" height="1.7" rx=".3" transform="rotate(45 12 18.7)" fill="#F43F5E"/><circle cx="16" cy="18.7" r=".9" fill="#38BDF8"/>'+
  '<circle cx="11.6" cy="4" r=".3" fill="#fff"/>';
 return h+'</svg>'}
function kcDefs(){if(!document.getElementById('kc-defs')){var d=document.createElement('div');d.id='kc-defs';d.innerHTML=KC_DEFS;document.body.appendChild(d)}}
if(document.body)kcDefs();else document.addEventListener('DOMContentLoaded',kcDefs);
function tierCrown(k,sz){k=tierKey(k)||'vip';return '<span class="ucr" title="'+esc(tierName(k))+'">'+crown(k,sz||17)+'</span>'}
function tierBadge(k){k=tierKey(k)||'vip';return '<span class="tb tb-'+k+'" dir="auto">'+tierName(k)+'</span>'}
function nodeTiers(n){var l=(n&&n.allowed_tiers)||[];l=l.map(tierKey).filter(Boolean);return l.length?l:TIER_KEYS.slice()}

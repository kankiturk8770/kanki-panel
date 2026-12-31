/// 3.77: one «Users» list for every core that opens on «Online» (then Offline, All, Finished), no separate Xray
/// users list, and the free trials on their own page of the same section
#[test]
fn one_users_list_opens_on_online_and_trials_live_apart() {
    let js = super::PANEL_JS;
    // 4.6.6: four one-line pills with CSS dots. Whoever is not online is offline, and whoever cannot connect (expired,
    // out of volume or switched off) is finished: no account is left out of both
    assert!(js.contains(
        "S.filter=['online','offline','all','finished'].indexOf(S.goF)>=0?S.goF:'online'"
    ));
    assert!(
        js.contains(
            "'Online','online'],['n',l.filter(function(u){return !isOn(u)}).length,'Offline','offline'],['',l.length,'All','all'],['y',l.filter(function(u){return ustate(u)!='active'}).length,'Finished','finished']]"
        ) && js.contains("(f=='online'?isOn(u):f=='offline'?!isOn(u):f=='all'?true:ustate(u)!='active')")
            && js.contains("<span class=\"dot '+x[0]+'\"></span>")
    );
    assert!(
        !js.contains("'Xray users','xray'")
            && !js.contains("['users','Xray users']")
            && !js.contains("function xrUsersTab")
    );
    assert!(
        js.contains(
            "['users','Users','users',[['users','','Users'],['trials','','Trials']],'Customers']"
        ) && js.contains("window.p_trials=function(){")
    );
    // the router knows both pages (a page it does not know opens the dashboard)
    assert!(js.contains("['trials','Trials','users'],"));
    assert!(
        js.contains("api('GET','/api/trials')") && js.contains("api('DELETE','/api/trials/'+id)")
    );
    // 4.1: what is sold is managed in the sales bot; the panel only connects the two bots, in Settings, and the logs
    // are at the bottom of the dashboard
    assert!(!js.contains("p_plans") && !js.contains("/api/plans") && !js.contains("'Sales'"));
    assert!(js.contains("['settings','','General'],['bots','','Bots']"));
    assert!(js.contains("[['dash','','Dashboard'],['traffic','','Traffic']]"));
}

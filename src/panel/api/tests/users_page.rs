/// 3.77: one «Users» list for every core that opens on «Online» (then All, Finished), no separate Xray
/// users list, and the free trials on their own page of the same section
#[test]
fn one_users_list_opens_on_online_and_trials_live_apart() {
    let js = super::PANEL_JS;
    // 3.79: three compact one-line pills in one row (Online first, then All and Finished; no Offline tab), CSS dots
    assert!(js.contains("S.filter=['online','all','finished'].indexOf(S.goF)>=0?S.goF:'online'"));
    assert!(
        js.contains("'Online','online'],['',l.length,'All','all'],['y',")
            && js.contains("'Finished','finished']]")
            && js.contains("<span class=\"dot '+x[0]+'\"></span>")
    );
    assert!(!js.contains("'Offline','offline']"));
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

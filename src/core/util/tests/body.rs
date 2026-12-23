/// a local server answering `body`, once, with or without a length
async fn serve(body: Vec<u8>, with_len: bool) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        // the whole request head is read before the answer goes out
        let mut req = Vec::new();
        let mut b = [0u8; 512];
        while !req.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = s.read(&mut b).await.unwrap();
            assert!(n > 0, "the request ended early");
            req.extend_from_slice(&b[..n]);
        }
        let head = if with_len {
            format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            )
        } else {
            "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n".to_string()
        };
        s.write_all(head.as_bytes()).await.unwrap();
        s.write_all(&body).await.unwrap();
        s.shutdown().await.unwrap();
    });
    format!("http://{}/", addr)
}

#[tokio::test]
async fn an_answer_past_the_cap_is_refused_with_or_without_a_length() {
    let http = reqwest::Client::new();
    for with_len in [true, false] {
        let u = serve(vec![b'a'; 100], with_len).await;
        assert_eq!(
            super::body_capped(http.get(&u).send().await.unwrap(), 100)
                .await
                .unwrap()
                .len(),
            100
        );
        let u = serve(vec![b'a'; 101], with_len).await;
        assert!(
            super::body_capped(http.get(&u).send().await.unwrap(), 100)
                .await
                .is_err(),
            "length given: {}",
            with_len
        );
    }
}

Build an HTTP request from its method, URL, query parameters, headers and body.

Implement [`new`](RequestBuilder::new), [`param`](RequestBuilder::param),
[`header`](RequestBuilder::header) and [`body`](RequestBuilder::body).
The default batch methods apply each parameter or header in iteration order.

To customize how the client sends prepared requests, implement [`HttpTransport`]
and install it with [`crate::client::ClientBuilder::http_transport`].

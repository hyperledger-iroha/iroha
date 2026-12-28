"""Check the public liveness response of the deployed peer."""


def test_health_ignores_unrelated_query_parameters(
    GIVEN_get_request_to_health_endpoint_is_sent,
    GIVEN_get_request_with_unexpected_param_to_health_enpoint_is_sent,
):
    for response in (
        GIVEN_get_request_to_health_endpoint_is_sent,
        GIVEN_get_request_with_unexpected_param_to_health_enpoint_is_sent,
    ):
        assert response.status_code == 200
        assert response.headers["Content-Type"].split(";")[0] == "text/plain"
        assert response.text == "Healthy"

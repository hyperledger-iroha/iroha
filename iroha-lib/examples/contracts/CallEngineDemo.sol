// SPDX-License-Identifier: Apache-2.0
pragma solidity ^0.8.0;

/// Minimal contract used by CallEngineExample: stores one uint256 value.
/// Function selectors match the acceptance-test contract (setA/getA),
/// so the example's hand-encoded calldata stays valid.
contract CallEngineDemo {
    uint256 private a;

    function setA(uint256 _a) public {
        a = _a;
    }

    function getA() public view returns (uint256) {
        return a;
    }
}

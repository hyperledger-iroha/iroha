// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.4.26;

contract NativeCommands {
    function() external {
        assembly {
            calldatacopy(0, 0, calldatasize)
            if iszero(delegatecall(gas, 0xa6abc17819738299b3b2c1ce46d55c74f04e290c,
                                   0, calldatasize, 0, 0)) { revert(0, 0) }
        }
    }
}

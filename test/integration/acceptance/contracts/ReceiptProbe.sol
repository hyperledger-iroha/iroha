pragma solidity 0.4.26;

contract ReceiptProbe {
    function() external {
        assembly {
            // A one-byte marker produces two ordered LOG2 events and a result.
            if eq(calldatasize, 1) {
                let marker := byte(0, calldataload(0))
                mstore8(0, marker)
                log2(0, 1, 0xbb, 0xaa)
                mstore8(0, add(marker, 1))
                log2(0, 1, 0xaa, 0xbb)
                return(0, 1)
            }

            // Forward getEngineReceipts(string) to the Burrow service contract.
            calldatacopy(0, 0, calldatasize)
            if iszero(delegatecall(gas, 0xa6abc17819738299b3b2c1ce46d55c74f04e290c,
                                   0, calldatasize, 0, 0)) {
                mstore8(0, 0xff)
                return(0, 1)
            }
            returndatacopy(0, 0, returndatasize)
            // Return the native's JSON bytes, without ABI length or padding.
            let offset := mload(0)
            return(add(offset, 32), mload(offset))
        }
    }
}
